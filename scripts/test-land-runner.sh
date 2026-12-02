#!/usr/bin/env bash
# land-runner.sh against a throwaway bare origin, a fake `gh` and a fake gate
# (red iff the tree holds a file named BAD):
# - a red batch is split until the failing PR is alone; it is ejected with
#   the log, the others land;
# - a PR that conflicts with main is ejected, one that conflicts only with
#   its batch stays queued and lands in the next batch;
# - the merge commit carries the PR body's closing keywords;
# - main moving during the gate: a document on main does not cost the batch
#   its gate, anything else does;
# - a merged PR labelled `verify-after` is gated on main: green drops the
#   label, red comments, labels it `verify-failed` and opens an issue.
# Usage: scripts/test-land-runner.sh   (exit 0 = all hold)
set -u
here=$(cd "$(dirname "$0")" && pwd)
H=$(mktemp -d)
trap 'rm -rf -- "$H"' EXIT
fail=0
ok() { if eval "$2"; then :; else echo "land-runner test: FAILED: $1"; fail=1; fi; }

export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@t GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@t
git init -q --bare "$H/origin.git"
git init -q -b main "$H/repo" && cd "$H/repo" || exit 1
git remote add origin "$H/origin.git"
echo base >shared.txt && git add . && git commit -qm base && git push -q origin main

# pr N FILE CONTENT [BODY]: a PR whose branch writes CONTENT to FILE.
pr() {
  git checkout -q -b "b$1" main
  echo "$3" >"$2" && git add . && git commit -qm "pr $1"
  git push -q origin "HEAD:refs/pull/$1/head"
  git checkout -q main
  mkdir -p "$H/gh/$1"
  echo OPEN >"$H/gh/$1/state"; echo queued >"$H/gh/$1/labels"
  echo "b$1" >"$H/gh/$1/branch"; echo "${4:-}" >"$H/gh/$1/body"
}

mkdir -p "$H/bin"
cat >"$H/bin/gh" <<'GH'
#!/usr/bin/env bash
# The calls land-runner.sh makes, answered from $FAKE_GH/<pr>/.
G=$FAKE_GH
args="$*"
case "$1 $2" in
  "label create") exit 0 ;;
  "pr list")
    for d in "$G"/[0-9]*/; do
      n=$(basename "$d")
      case $args in
        *verify-after*)
          [ "$(cat "$d/state")" = MERGED ] && grep -qx verify-after "$d/labels" && echo "$n $(cat "$d/merge")" ;;
        *)
          [ "$(cat "$d/state")" = OPEN ] && grep -qx queued "$d/labels" && echo "$n" ;;
      esac
    done ;;
  "issue create") echo "$args" >>"$G/issues" ;;
  "pr view")
    n=$3 d=$G/$3
    case $args in
      *state,headRefName*)
        q=false; grep -qx queued "$d/labels" && q=true
        printf '%s\t%s\t%s\t%s\n' "$(cat "$d/state")" "$(cat "$d/branch")" "$q" "title $n" ;;
      *"--json body"*) cat "$d/body" ;;
      *state,headRefOid*)
        printf '%s\t%s\n' "$(cat "$d/state")" "$(git -C "$FAKE_ORIGIN" rev-parse "refs/pull/$n/head")" ;;
    esac ;;
  "pr edit")
    d=$G/$3; shift 3
    while [ "$#" -gt 0 ]; do
      case $1 in
        --remove-label) sed -i "/^$2\$/d" "$d/labels"; shift ;;
        --add-label) echo "$2" >>"$d/labels"; shift ;;
      esac
      shift
    done ;;
  "pr comment")
    d=$G/$3; shift 3
    while [ "$#" -gt 0 ]; do [ "$1" = -F ] && cat "$2" >>"$d/comments"; shift; done ;;
  "pr close") echo CLOSED >"$G/$3/state" ;;
  *) echo "fake gh: unexpected: $args" >&2; exit 1 ;;
esac
GH
chmod +x "$H/bin/gh"

run() {
  PATH="$H/bin:$PATH" FAKE_GH="$H/gh" FAKE_ORIGIN="$H/origin.git" \
    LAND_RUNNER_REPO="$H/repo" LAND_RUNNER_DIR="$H/runner" LAND_RUNNER_ONCE=1 \
    LAND_RUNNER_SETTLE=0 LAND_RUNNER_MIN_DISK_GB=0 LAND_WITHOUT_E2E_FIXTURES=1 \
    LAND_RUNNER_GATE_CMD='echo gate-ran >>"$GATE_COUNT"; if [ -e BAD ]; then echo "BAD is here"; exit 1; fi' \
    GATE_COUNT="$H/gates" "$here/land-runner.sh" >"$H/out.log" 2>&1
}
on_main() { git -C "$H/origin.git" cat-file -e "main:$1" 2>/dev/null; }

pr 1 one.txt 1 "Closes #101 and fixes #102"
pr 2 two.txt 2
pr 3 BAD x
pr 4 four.txt 4
pr 5 shared.txt five        # conflicts with pr 6 only
pr 6 shared.txt six
run
ok "the good PRs of a red batch land" 'on_main one.txt && on_main two.txt && on_main four.txt'
ok "the failing PR does not land" '! on_main BAD'
ok "the failing PR is ejected with the log" \
  'grep -qx land-failed "$H/gh/3/labels" && ! grep -qx queued "$H/gh/3/labels" && grep -q "BAD is here" "$H/gh/3/comments"'
ok "landed PRs are closed when GitHub did not mark them" '[ "$(cat "$H/gh/1/state")" = CLOSED ]'
ok "the merge commit closes the PR's issues" \
  'git -C "$H/origin.git" log main --format=%B | grep -qx "Closes #101" && git -C "$H/origin.git" log main --format=%B | grep -qx "Closes #102"'
ok "one merge commit per PR" \
  'git -C "$H/origin.git" log main --format=%s | grep -qx "Merge pull request #4 from b4"'
ok "pr 5 lands; pr 6, in conflict with it, stays queued" \
  '[ "$(git -C "$H/origin.git" show main:shared.txt)" = five ] && grep -qx queued "$H/gh/6/labels" && [ "$(cat "$H/gh/6/state")" = OPEN ]'
# [1..6] red, [1,2,3] red, [1,2] green, [3] red, [4,5] green ([6] deferred).
ok "a red batch of 6 costs 5 gates" '[ "$(wc -l <"$H/gates")" -eq 5 ]'

run # the next batch: pr 6 now conflicts with main itself
ok "a PR in conflict with main is ejected" \
  'grep -qx land-failed "$H/gh/6/labels" && grep -q "merge conflict" "$H/gh/6/comments"'
ok "no gate runs for it" '[ "$(wc -l <"$H/gates")" -eq 5 ]'

# main moved during the gate by a commit that needs the test lanes: nothing
# is pushed, the PR stays queued.
pr 7 seven.txt 7
git -C "$H/repo" pull -q origin main
mkdir -p "$H/repo/scripts" "$H/repo/docs"
echo x >"$H/repo/scripts/x.sh" && git -C "$H/repo" add scripts
PATH="$H/bin:$PATH" FAKE_GH="$H/gh" FAKE_ORIGIN="$H/origin.git" \
  LAND_RUNNER_REPO="$H/repo" LAND_RUNNER_DIR="$H/runner" LAND_RUNNER_ONCE=1 LAND_RUNNER_SETTLE=0 \
  LAND_RUNNER_MIN_DISK_GB=0 LAND_WITHOUT_E2E_FIXTURES=1 \
  LAND_RUNNER_GATE_CMD="git -C $H/repo commit -q -m by-hand && git -C $H/repo push -q origin main" \
  "$here/land-runner.sh" >"$H/out2.log" 2>&1
ok "a push that is not a fast-forward lands nothing" \
  '! on_main seven.txt && grep -qx queued "$H/gh/7/labels" && [ "$(cat "$H/gh/7/state")" = OPEN ]'
run
ok "and the PR lands in the next batch" 'on_main seven.txt'

# main moved during the gate by a document: the batch lands on top of it,
# with the one gate it already passed.
pr 8 eight.txt 8
git -C "$H/repo" pull -q origin main
echo x >"$H/repo/docs/x.md" && git -C "$H/repo" add docs
before=$(wc -l <"$H/gates")
PATH="$H/bin:$PATH" FAKE_GH="$H/gh" FAKE_ORIGIN="$H/origin.git" \
  LAND_RUNNER_REPO="$H/repo" LAND_RUNNER_DIR="$H/runner" LAND_RUNNER_ONCE=1 LAND_RUNNER_SETTLE=0 \
  LAND_RUNNER_MIN_DISK_GB=0 LAND_WITHOUT_E2E_FIXTURES=1 GATE_COUNT="$H/gates" \
  LAND_RUNNER_GATE_CMD="echo gate-ran >>\"\$GATE_COUNT\"; git -C $H/repo commit -q -m a-document && git -C $H/repo push -q origin main" \
  "$here/land-runner.sh" >"$H/out3.log" 2>&1
ok "a document merged during the gate does not stop the batch" 'on_main eight.txt && on_main docs/x.md'
ok "and costs no second gate" '[ "$(wc -l <"$H/gates")" -eq $((before + 1)) ]'

# Low-risk merges: on main already, labelled verify-after.
# merged_low_risk N FILE: PR N, merged by hand, wrote FILE.
merged_low_risk() {
  git -C "$H/repo" pull -q origin main
  git -C "$H/repo" checkout -q -b "b$1" main
  echo x >"$H/repo/$2" && git -C "$H/repo" add . && git -C "$H/repo" commit -qm "pr $1"
  git -C "$H/repo" checkout -q main
  git -C "$H/repo" merge -q --no-ff -m "Merge pull request #$1" "b$1"
  git -C "$H/repo" push -q origin main
  mkdir -p "$H/gh/$1"
  echo MERGED >"$H/gh/$1/state"; echo verify-after >"$H/gh/$1/labels"
  git -C "$H/repo" rev-parse HEAD >"$H/gh/$1/merge"
}
merged_low_risk 20 twenty.txt
before=$(wc -l <"$H/gates")
run
ok "a good low-risk merge is gated once and loses its label" \
  '[ "$(wc -l <"$H/gates")" -eq $((before + 1)) ] && ! grep -qx verify-after "$H/gh/20/labels" && [ ! -e "$H/gh/issues" ]'
merged_low_risk 21 BAD
run
ok "a bad low-risk merge is reported on the PR and as an issue" \
  'grep -qx verify-failed "$H/gh/21/labels" && ! grep -qx verify-after "$H/gh/21/labels" && grep -q "BAD is here" "$H/gh/21/comments" && grep -q "main is red after a low-risk merge" "$H/gh/issues"'

[ "$fail" -eq 0 ] && echo "land-runner: all cases hold" || { echo "--- last runner output:"; cat "$H/out.log"; }
exit "$fail"

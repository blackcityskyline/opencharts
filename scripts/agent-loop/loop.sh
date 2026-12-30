#!/usr/bin/env bash
# Agent loop with escalation. Runs on the owner's workstation (not the box:
# the box cannot compile Rust), from the repository root, on `main`.
#
#   scripts/agent-loop/loop.sh            # until the roadmap is done or a step escalates
#   ONCE=1 scripts/agent-loop/loop.sh     # one step only
#
# Config (env, or scripts/agent-loop/config.env which is gitignored):
#   MODEL               opencode model id, e.g. tokenrouter/deepseek-v4.1-flash
#   ESCALATE_MODEL      optional stronger model for the last attempt
#   AGENT_CMD           override the agent invocation; the prompt is appended as last arg
#   MAX_ATTEMPTS        attempts per step before escalating (default 3)
#   STEP_TIMEOUT        per attempt, timeout(1) syntax (default 40m)
#   RATE_SLEEP          sleep after a rate-limit/quota error (default 30m)
#   TELEGRAM_BOT_TOKEN, TELEGRAM_CHAT_ID   escalation and progress messages
#   NOTIFY_PROGRESS=1   also message every finished step
#   NO_PUSH=1           commit locally only (dry runs)
#   GATE_TS, GATE_RUST  override the gate commands (tests of this script)
#
# Exit codes: 0 roadmap done / ONCE finished, 1 escalated, 2 environment problem.

set -uo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(git -C "$HERE" rev-parse --show-toplevel)"
cd "$ROOT" || exit 2
[ -f "$HERE/config.env" ] && . "$HERE/config.env"

MAX_ATTEMPTS="${MAX_ATTEMPTS:-3}"
STEP_TIMEOUT="${STEP_TIMEOUT:-40m}"
RATE_SLEEP="${RATE_SLEEP:-30m}"
GATE_TS="${GATE_TS:-npm run typecheck && npm run lint && npm test && npm run e2e:ocd}"
GATE_RUST="${GATE_RUST:-cd server && cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test}"
BRANCH="$(git rev-parse --abbrev-ref HEAD)"
LOGDIR="$ROOT/.agent-loop"
mkdir -p "$LOGDIR"
RM="python3 $HERE/roadmap.py"
REPO_URL="$(git remote get-url origin | sed -E 's#git@github.com:#https://github.com/#; s#\.git$##')"

# Paths the agent must never change. Matched as prefixes.
FORBIDDEN=(scripts/agent-loop/ docs/PIPELINE.md .env deploy/.env.api scripts/check-bundle-size.mjs)

log() { printf '[%s] %s\n' "$(date +%H:%M:%S)" "$*" >&2; }

notify() {
  log "notify: $1"
  [ -n "${TELEGRAM_BOT_TOKEN:-}" ] && [ -n "${TELEGRAM_CHAT_ID:-}" ] || return 0
  curl -fsS -m 20 "https://api.telegram.org/bot${TELEGRAM_BOT_TOKEN}/sendMessage" \
    --data-urlencode "chat_id=${TELEGRAM_CHAT_ID}" \
    --data-urlencode "text=$1" \
    --data-urlencode "disable_web_page_preview=true" >/dev/null || log "telegram send failed"
}

push() { [ -n "${NO_PUSH:-}" ] || git push -q origin "$@"; }

changed_files() { # vs $BASE, including untracked
  { git diff --name-only "$BASE"; git ls-files --others --exclude-standard; } | sort -u
}

render_prompt() { # $1 step id, $2 retry text
  STEP_BLOCK="$($RM block "$1")" STEP_ID="$1" RETRY="$2" python3 - "$HERE/prompt.md" <<'PY'
import os, sys
t = open(sys.argv[1], encoding="utf-8").read()
for k in ("STEP_ID", "STEP_BLOCK", "RETRY"):
    t = t.replace("{{%s}}" % k, os.environ[k])
print(t)
PY
}

run_agent() { # $1 prompt, $2 model, $3 logfile → exit code of the agent
  if [ -n "${AGENT_CMD:-}" ]; then
    timeout "$STEP_TIMEOUT" bash -c "$AGENT_CMD \"\$1\"" _ "$1" >"$3" 2>&1
  else
    timeout "$STEP_TIMEOUT" opencode run ${2:+--model "$2"} "$1" >"$3" 2>&1
  fi
}

# → prints a reason and returns 1 when a guard trips; reason starts with
#   "hard:" for things a retry must not paper over.
guards() {
  local files f p
  files="$(changed_files)"
  [ -n "$files" ] || { echo "no changes"; return 1; }
  for f in $files; do
    for p in "${FORBIDDEN[@]}"; do
      [[ "$f" == "$p"* ]] && { echo "hard: touched forbidden path $f"; return 1; }
    done
  done
  # Existing tests that lost assertions.
  local weakened
  weakened="$(git diff -U0 "$BASE" -- '*.test.ts' '*.test.tsx' 'server/**/*.rs' 'server/fixtures/*' \
    | grep -E '^-[^-]' | grep -cE 'expect\(|assert|#\[test\]|"expected"' || true)"
  [ "${weakened:-0}" -gt 0 ] && { echo "hard: removed or changed $weakened existing assertion line(s)"; return 1; }
  return 0
}

gate() { # → output in $1; returns gate status
  local files ts=0 rust=0
  files="$(changed_files)"
  grep -qE '^(src/|examples/|e2e/|public/|index\.html|package|vite|vitest|tsconfig|eslint|server/fixtures/)' <<<"$files" && ts=1
  grep -qE '^server/' <<<"$files" && [ -f server/Cargo.toml ] && rust=1
  : >"$1"
  if [ $ts = 1 ]; then echo "== TS gate" >>"$1"; bash -c "$GATE_TS" >>"$1" 2>&1 || return 1; fi
  if [ $rust = 1 ]; then echo "== Rust gate" >>"$1"; bash -c "$GATE_RUST" >>"$1" 2>&1 || return 1; fi
  git diff --check "$BASE" >>"$1" 2>&1 || return 1
  return 0
}

escalate() { # $1 step, $2 reason, $3 last gate log, $4 last agent log, $5 attempts
  local stamp branch file
  stamp="$(date +%Y%m%d-%H%M%S)"
  branch="stuck/${1}-${stamp}"
  while git show-ref -q --verify "refs/heads/$branch"; do branch="${branch}x"; done
  file="docs/escalations/${1}-${stamp}.md"
  mkdir -p docs/escalations
  {
    echo "# Escalation: step $1"
    echo
    echo "- reason: $2"
    echo "- attempts: $5"
    echo "- base: \`$BASE\` on \`$BRANCH\`"
    echo "- model: ${MODEL:-default}${ESCALATE_MODEL:+, last attempt $ESCALATE_MODEL}"
    echo
    echo "## Step"
    echo
    $RM block "$1"
    echo
    echo "## Files changed"
    echo
    echo '```'
    git diff --stat "$BASE"; git ls-files --others --exclude-standard
    echo '```'
    echo
    echo "## Gate output (tail)"
    echo
    echo '```'
    [ -f "$3" ] && tail -n 120 "$3"
    echo '```'
    echo
    echo "## Agent output (tail)"
    echo
    echo '```'
    [ -f "$4" ] && tail -n 80 "$4"
    echo '```'
  } >"$file"

  # Keep the failed attempt on its own branch for the planner to read.
  git checkout -q -b "$branch" || { log "cannot create $branch, leaving the tree as is"; exit 2; }
  git add -A
  git commit -q -m "wip(stuck): step $1 — $2" --no-verify
  push -u "$branch" 2>/dev/null
  git checkout -q "$BRANCH" || exit 2
  git reset -q --hard "$BASE"
  git clean -fdq -e .agent-loop -e scripts/agent-loop/config.env

  $RM mark-blocked "$1" "escalated ($2), see branch $branch"
  git add docs/ROADMAP.md
  git commit -q -m "chore(loop): block step $1"
  push "$BRANCH"
  [ -n "${NO_PUSH:-}" ] || git branch -q -D "$branch"

  notify "⛔ opencharts: step $1 escalated
reason: $2
branch: $REPO_URL/tree/$branch

Tell the planner: «эскалация $1»"
}

do_step() { # $1 step id → 0 done, 1 escalated
  local step="$1" attempt=1 rate_hits=0 retry="" model reason glog alog rc msg
  BASE="$(git rev-parse HEAD)"
  while [ "$attempt" -le "$MAX_ATTEMPTS" ]; do
    model="${MODEL:-}"
    [ "$attempt" -eq "$MAX_ATTEMPTS" ] && [ -n "${ESCALATE_MODEL:-}" ] && model="$ESCALATE_MODEL"
    alog="$LOGDIR/${step}-a${attempt}.agent.log"
    glog="$LOGDIR/${step}-a${attempt}.gate.log"
    log "step $step attempt $attempt/${MAX_ATTEMPTS} model=${model:-default}"

    run_agent "$(render_prompt "$step" "$retry")" "$model" "$alog"; rc=$?

    if [ $rc -ne 0 ] && [ $rc -ne 124 ] && grep -qiE '429|rate.?limit|quota|insufficient.?(balance|credit)|daily limit' "$alog"; then
      rate_hits=$((rate_hits + 1))
      if [ $rate_hits -ge 3 ]; then
        notify "⏸ opencharts: model limit hit 3× on step $step, loop paused. Re-run loop.sh later."
        exit 2
      fi
      log "rate limited, sleeping $RATE_SLEEP"; sleep "$RATE_SLEEP"; continue
    fi

    # The agent must not commit; fold any commits back into the working tree.
    [ "$(git rev-parse HEAD)" != "$BASE" ] && git reset -q --soft "$BASE"

    # A `> blocked:` the agent wrote is an escalation, any other roadmap edit is reverted.
    if git diff --quiet "$BASE" -- docs/ROADMAP.md; then :; elif $RM has-blocked "$step"; then
      reason="agent blocked: $(git diff "$BASE" -- docs/ROADMAP.md | grep -E '^\+.*> blocked:' | sed 's/.*> blocked: *//' | head -1)"
      git checkout -q "$BASE" -- docs/ROADMAP.md
      escalate "$step" "$reason" "$glog" "$alog" "$attempt"; return 1
    else
      git checkout -q "$BASE" -- docs/ROADMAP.md
    fi

    if [ $rc -eq 124 ]; then
      reason="timeout after $STEP_TIMEOUT"
    elif reason="$(guards)"; then
      if gate "$glog"; then
        $RM tick "$step"
        msg="$($RM message "$step")"
        git add -A
        git commit -q -m "$msg" -m "Roadmap step $step." || { log "commit failed"; exit 2; }
        push "$BRANCH"
        log "step $step done: $msg"
        [ -n "${NOTIFY_PROGRESS:-}" ] && notify "✅ opencharts $step: $msg"
        return 0
      fi
      reason="gate failed"
    fi
    if [[ "$reason" == hard:* ]]; then
      escalate "$step" "${reason#hard: }" "$glog" "$alog" "$attempt"; return 1
    fi
    log "attempt $attempt failed: $reason"
    retry="## Previous attempt failed: $reason

Your changes from that attempt are still in the working tree. Fix them; do not start over unless they are unsalvageable. Last gate output:

\`\`\`
$( [ -f "$glog" ] && tail -n 60 "$glog")
\`\`\`"
    attempt=$((attempt + 1))
  done
  escalate "$step" "$reason after $MAX_ATTEMPTS attempts" "$glog" "$alog" "$MAX_ATTEMPTS"
  return 1
}

# ── main ──
command -v python3 >/dev/null || { log "python3 missing"; exit 2; }
[ -n "${AGENT_CMD:-}" ] || command -v opencode >/dev/null || { log "opencode missing"; exit 2; }
if [ -n "$(git status --porcelain --untracked-files=normal | grep -v '^?? .agent-loop/')" ]; then
  notify "⚠️ opencharts loop: working tree is dirty, not starting."; exit 2
fi
[ -n "${NO_PUSH:-}" ] || git pull -q --ff-only origin "$BRANCH" || { notify "⚠️ opencharts loop: pull failed on $BRANCH"; exit 2; }

while :; do
  next="$($RM next)"
  if [ -z "$next" ]; then notify "🏁 opencharts: roadmap done, nothing left."; exit 0; fi
  if [[ "$next" == BLOCKED* ]]; then
    notify "⛔ opencharts: step ${next#BLOCKED } is still blocked. Resolve it with the planner."; exit 1
  fi
  do_step "$next" || exit 1
  [ -n "${ONCE:-}" ] && exit 0
done

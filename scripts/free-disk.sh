#!/usr/bin/env bash
# Keep the checkout small: Rust build dirs are the only thing that grows to
# tens of GB. When their total passes BUDGET_KB and no cargo/rustc is running,
# remove them; the next build recreates what it needs.
#
#   scripts/free-disk.sh              # clean now if over budget
#   DRY_RUN=1 scripts/free-disk.sh    # show what it would remove
#   scripts/free-disk.sh --install    # hourly systemd user timer
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BUDGET_KB="${BUDGET_KB:-8388608}" # 8 GiB; a full build is ~0.5 GiB here
UNITS="$HOME/.config/systemd/user"

targets() {
  find "$ROOT/server" -type d -name target -prune 2>/dev/null
}

if [[ "${1:-}" == "--install" ]]; then
  mkdir -p "$UNITS"
  cat >"$UNITS/ocd-free-disk.service" <<EOF
[Unit]
Description=Clean OpenCharts Rust build dirs when they grow past budget

[Service]
Type=oneshot
ExecStart=$ROOT/scripts/free-disk.sh
EOF
  cat >"$UNITS/ocd-free-disk.timer" <<'EOF'
[Unit]
Description=Hourly OpenCharts disk check

[Timer]
OnCalendar=hourly
Persistent=true

[Install]
WantedBy=timers.target
EOF
  systemctl --user daemon-reload
  systemctl --user enable --now ocd-free-disk.timer
  systemctl --user list-timers ocd-free-disk.timer --no-pager | sed -n '2p'
  exit 0
fi

# Never pull the rug out from under a running compile or test.
if pgrep -x cargo >/dev/null || pgrep -x rustc >/dev/null; then
  echo "build running, skipped" >&2
  exit 0
fi

mapfile -t dirs < <(targets)
[[ ${#dirs[@]} -eq 0 ]] && exit 0

total_kb=0
for dir in "${dirs[@]}"; do
  kb=$(du -sk "$dir" | cut -f1)
  total_kb=$((total_kb + kb))
done

if (( total_kb <= BUDGET_KB )); then
  exit 0
fi

for dir in "${dirs[@]}"; do
  size=$(du -sh "$dir" | cut -f1)
  echo "removing $dir ($size)"
  if [[ "${DRY_RUN:-0}" == "1" ]]; then continue; fi
  rm -rf -- "$dir"
done
echo "freed $((total_kb / 1024)) MiB (budget $((BUDGET_KB / 1024)) MiB)"

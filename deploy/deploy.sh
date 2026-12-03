#!/usr/bin/env bash
# Pull the source repo, mirror the prebuilt `deploy` branch and restart the
# static container. CI builds dist/; this host never runs npm.
set -euo pipefail

SRC="${SRC:-$HOME/opencharts}"
SITE="${SITE:-$HOME/opencharts-site}"

# History is rewritten on our side (upstream merges, force-pushed CI), so a
# fast-forward pull is not reliable: mirror the remote branch instead.
git -C "$SRC" fetch origin main
git -C "$SRC" reset --hard origin/main
git -C "$SITE" fetch origin deploy
git -C "$SITE" reset --hard origin/deploy

cd "$SRC/deploy"
SITE_DIR="$SITE" docker compose up -d

IP="$(ip -4 route get 1.1.1.1 2>/dev/null | awk '{print $7; exit}')"
echo "deployed: http://${IP:-localhost}:3001"

#!/usr/bin/env bash
# Pull the source repo, then fast-forward the prebuilt `deploy` branch and
# restart the static container. CI builds dist/; this host never runs npm.
set -euo pipefail

SRC="${SRC:-$HOME/opencharts}"
SITE="${SITE:-$HOME/opencharts-site}"

git -C "$SRC" pull --ff-only
git -C "$SITE" fetch --depth 1 origin deploy
git -C "$SITE" reset --hard origin/deploy

cd "$SRC/deploy"
SITE_DIR="$SITE" docker compose up -d

echo "deployed: http://$(hostname -I | awk '{print $1}'):3001"

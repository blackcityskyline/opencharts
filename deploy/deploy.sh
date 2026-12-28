#!/usr/bin/env bash
# Pull the source repo, mirror the prebuilt `deploy` branch and restart the
# static container. CI builds dist/; this host never runs npm.
set -euo pipefail

SRC="${SRC:-$HOME/opencharts}"
SITE="${SITE:-$HOME/opencharts-site}"

IP="$(ip -4 route get 1.1.1.1 2>/dev/null | awk '{print $7; exit}')"

# History is rewritten on our side (upstream merges, force-pushed CI), so a
# fast-forward pull is not reliable: mirror the remote branch instead.
git -C "$SRC" fetch origin main
git -C "$SRC" reset --hard origin/main
git -C "$SITE" fetch origin deploy
git -C "$SITE" reset --hard origin/deploy

# The clipboard API needs a secure context, so the same site is served over
# TLS on 3443. The certificate is self-signed: browsers warn once, and the
# page is a secure context after accepting. Kept outside git, key included.
CERTS="$SRC/deploy/certs"
if [ ! -f "$CERTS/fullchain.pem" ]; then
  mkdir -p "$CERTS"
  openssl req -x509 -newkey rsa:2048 -sha256 -nodes -days 825 \
    -subj "/CN=opencharts.local" \
    -addext "subjectAltName=DNS:opencharts.local,IP:${IP:-127.0.0.1}" \
    -keyout "$CERTS/privkey.pem" -out "$CERTS/fullchain.pem" 2>/dev/null
  chmod 600 "$CERTS/privkey.pem"
fi

if [ ! -f "$SRC/deploy/.env.api" ]; then
  echo "deploy/.env.api is missing: copy deploy/.env.api.example and fill" >&2
  echo "OCD_PASSWORD, OANDA_TOKEN and OANDA_ACCOUNT_ID before deploying." >&2
  exit 1
fi

cd "$SRC/deploy"
docker compose pull

# 73.16: prove the new image's migrations keep every child row on a copy of the
# newest backup before the live API container runs them on the real database.
docker compose run --rm --no-deps --entrypoint sh api -c '
  set -eu
  latest=""
  for manifest in /data/backups/*/manifest.json; do
    [ -f "$manifest" ] || continue
    dir="${manifest%/manifest.json}"
    candidate="$dir/ocd.sqlite"
    [ -f "$candidate" ] || continue
    if [ -z "$latest" ] || [ "$candidate" -nt "$latest" ]; then
      latest="$candidate"
    fi
  done
  if [ -z "$latest" ]; then
    echo "migrate-check: no backup snapshot under /data/backups; create one before deploying" >&2
    exit 1
  fi
  exec /ocd migrate-check "$latest"
'

SITE_DIR="$SITE" docker compose up -d
# nginx.conf is a single-file bind mount: the container keeps the inode it
# started with, and `git reset --hard` replaces the file. Without the restart a
# config-only change would deploy nothing.
docker compose restart web

echo "deployed: http://${IP:-localhost}:3001 (301s to https://${IP:-localhost}:3443)"
echo "deployed: https://${IP:-localhost}:3443 (self-signed certificate)"

#!/usr/bin/env bash
# One-command deploy (docs/PIPELINE.md → Fast mode): mirror the source and
# prebuilt site branches, back up only when a migration is pending, tag the
# previous API image for rollback, verify migrations on a backup copy, roll
# out, wait for health, run the smoke test on a temporary user (removed
# after), and print the ten-line summary.
set -euo pipefail

SRC="${SRC:-$HOME/opencharts}"
SITE="${SITE:-$HOME/opencharts-site}"
IMAGE="${OCD_IMAGE:-ghcr.io/blackcityskyline/ocd:latest}"
ROLLBACK_TAG="${OCD_ROLLBACK_TAG:-ghcr.io/blackcityskyline/ocd:rollback}"
BASE="https://127.0.0.1:3443"

IP="$(ip -4 route get 1.1.1.1 2>/dev/null | awk '{print $7; exit}' || true)"
PREV_COMMIT="$(git -C "$SRC" rev-parse --short HEAD 2>/dev/null || true)"
PREV_IMAGE_ID="$(docker inspect --format '{{.Image}}' opencharts-api 2>/dev/null || true)"

# The smoke script needs curl and Node 22; check before changing anything.
for tool in git docker curl node; do
  command -v "$tool" >/dev/null || {
    echo "deploy: $tool is required" >&2
    exit 2
  }
done
NODE_VERSION="$(node --version 2>/dev/null || true)"
NODE_MAJOR="${NODE_VERSION#v}"
NODE_MAJOR="${NODE_MAJOR%%.*}"
if [[ ! $NODE_MAJOR =~ ^[0-9]+$ ]] || (( NODE_MAJOR < 22 )); then
  echo "deploy: node 22 or newer is required (running ${NODE_VERSION:-unknown})" >&2
  exit 2
fi

# History is rewritten on our side (upstream merges, force-pushed CI), so a
# fast-forward pull is not reliable: mirror the remote branch instead.
git -C "$SRC" fetch origin main
git -C "$SRC" reset --hard origin/main
NEW_COMMIT="$(git -C "$SRC" rev-parse HEAD)"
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
IMAGE_DIGEST_RAW="$(docker image inspect --format '{{if .RepoDigests}}{{index .RepoDigests 0}}{{else}}{{.Id}}{{end}}' "$IMAGE")"
IMAGE_DIGEST="${IMAGE_DIGEST_RAW##*@}"

# A migration pending on the live database means a fresh snapshot first.
SCHEMA_RAW="$(docker compose run --rm --no-deps --entrypoint sh api -c 'exec /ocd schema-status')"
PENDING="no"
if [[ $SCHEMA_RAW == *"pending=yes"* ]]; then
  PENDING="yes"
fi

BACKUP_PATH="none"
if [ "$PENDING" = "yes" ]; then
  BACKUP_JSON="$(docker compose run --rm --no-deps -T --entrypoint sh api -c 'exec /ocd backup create --json' </dev/null)"
  BACKUP_PATH="$(printf '%s' "$BACKUP_JSON" | node -e 'let s="";process.stdin.on("data",(d)=>(s+=d)).on("end",()=>process.stdout.write(JSON.parse(s).dir))')"
fi

# Keep the previously running image reachable under one stable tag.
ROLLBACK_RESULT="none"
if [ -n "$PREV_IMAGE_ID" ]; then
  docker tag "$PREV_IMAGE_ID" "$ROLLBACK_TAG"
  ROLLBACK_RESULT="${ROLLBACK_TAG} (commit ${PREV_COMMIT:-unknown})"
fi

# 73.16: verify the new image's migrations on a copy of the newest backup
# before the live API container runs them; a lost child row stops the deploy.
if [ "$PENDING" = "yes" ]; then
  docker compose run --rm --no-deps --entrypoint sh api -c 'exec /ocd migrate-check'
elif docker compose run --rm --no-deps -T --entrypoint sh api -c \
  'test -n "$(ls -d /data/backups/*/manifest.json 2>/dev/null)"' </dev/null >/dev/null 2>&1; then
  docker compose run --rm --no-deps --entrypoint sh api -c 'exec /ocd migrate-check'
else
  echo "migration-check: skipped (no backup snapshot, no migrations pending)"
fi

SITE_DIR="$SITE" docker compose up -d
# nginx.conf is a single-file bind mount: the container keeps the inode it
# started with, and `git reset --hard` replaces the file. Without the restart a
# config-only change would deploy nothing.
docker compose restart web

HEALTH="failed"
for _ in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23 24 25 26 27 28 29 30; do
  if curl -fsSk --max-time 5 "$BASE/api/health" 2>/dev/null | grep -q '"ok":true'; then
    HEALTH="ok"
    break
  fi
  sleep 2
done
if [ "$HEALTH" != "ok" ]; then
  echo "deploy: health check failed at $BASE/api/health" >&2
  docker compose logs api --tail 40 >&2 || true
  exit 1
fi

SCHEMA_RAW="$(docker compose exec -T api /ocd schema-status)"
SCHEMA_VERSION="$(printf '%s\n' "$SCHEMA_RAW" | sed -n 's/.*current=\([0-9][0-9]*\).*/\1/p' | head -1)"
SCHEMA_VERSION="${SCHEMA_VERSION:-unknown}"

# Smoke as a temporary non-owner user; always remove it, success or failure.
SMOKE_USER="smoke_$(date +%s)_$$"
SMOKE_PASSWORD="$(node -e 'process.stdout.write(require("node:crypto").randomBytes(16).toString("hex"))')"
SMOKE_USER_CREATED=0
cleanup_smoke_user() {
  if [ "$SMOKE_USER_CREATED" = "1" ]; then
    docker compose run --rm --no-deps -T --entrypoint sh api -c \
      'exec /ocd user-delete "$1"' sh "$SMOKE_USER" </dev/null >/dev/null 2>&1 || \
      echo "deploy: could not remove temporary smoke user $SMOKE_USER" >&2
    SMOKE_USER_CREATED=0
  fi
}
trap cleanup_smoke_user EXIT

printf '%s' "$SMOKE_PASSWORD" | docker compose run --rm --no-deps -T --entrypoint sh api -c \
  'exec /ocd user-create "$1"' sh "$SMOKE_USER" >/dev/null
SMOKE_USER_CREATED=1

SMOKE_RESULT="failed"
if SMOKE_INSECURE=1 SMOKE_USER="$SMOKE_USER" "$SRC/scripts/smoke.sh" "$BASE" "$SMOKE_PASSWORD"; then
  SMOKE_RESULT="ok"
fi
cleanup_smoke_user

echo "commit deployed: ${NEW_COMMIT}"
echo "image: ${IMAGE}"
echo "image digest: ${IMAGE_DIGEST}"
echo "schema version: ${SCHEMA_VERSION}"
echo "backup path: ${BACKUP_PATH}"
echo "health: ${HEALTH}"
echo "smoke: ${SMOKE_RESULT} (temporary user removed)"
echo "rollback tag: ${ROLLBACK_RESULT}"
echo "deployed: http://${IP:-localhost}:3001 (301s to https://${IP:-localhost}:3443)"
echo "deployed: https://${IP:-localhost}:3443 (self-signed certificate)"

if [ "$SMOKE_RESULT" != "ok" ]; then
  exit 1
fi

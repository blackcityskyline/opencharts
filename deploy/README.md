# Deploy

CI builds `dist/` and force-pushes it to the `deploy` branch. The little server
only pulls and serves files; it never runs `npm`.

## One-time setup on the host

```bash
git clone -b main https://github.com/blackcityskyline/opencharts.git ~/opencharts
git clone -b deploy https://github.com/blackcityskyline/opencharts.git ~/opencharts-site
chmod +x ~/opencharts/deploy/deploy.sh
```

Make sure the `deploy` branch exists first (push to `main` once and let Actions
finish), otherwise the second clone fails.

Ports `3001` (HTTP) and `3443` (HTTPS) must be free. The first run also needs
`openssl`, which generates the self-signed certificate into `deploy/certs/`
(git-ignored) for the HTTPS listener.

## Every deploy

```bash
~/opencharts/deploy/deploy.sh
```

That one command does the whole ritual, in order:

1. Fetches `origin/main` and `origin/deploy`, mirrors both into `~/opencharts`
   and `~/opencharts-site` with `reset --hard` (CI force-pushes `deploy` and
   upstream merges rewrite history), and pulls both images.
2. Reads the live database's schema version with `ocd schema-status`. When an
   embedded migration is pending it takes `ocd backup create --json` first;
   otherwise the backup path is `none`.
3. Tags the previously running API image as
   `ghcr.io/blackcityskyline/ocd:rollback` for rollback.
4. Runs `ocd migrate-check` on a temporary copy of the newest backup snapshot
   (fresh when a migration is pending; skipped only when no snapshot exists
   and nothing is pending). The check migrates the copy and compares row
   counts of `trades`, `trade_fills`, `trade_tags`, `notes`, `attachments` and
   `links` before and after; a mismatch or a failed check stops the deploy
   before the live database changes.
5. Rolls out with `docker compose up -d`, restarts `web` so an nginx config
   change takes effect, and waits for `/api/health`.
6. Creates a temporary non-owner user, runs `scripts/smoke.sh` against
   `https://127.0.0.1:3443` as that user, and removes the user afterwards
   (even when smoke fails).
7. Prints ten summary lines: commit deployed, image and digest, schema
   version, backup path (or `none`), health, smoke result, rollback tag and
   both site URLs.

`opencharts-web` (`nginx:1.27-alpine`) serves the static files and proxies
`/api/`, `/ws` and `/mcp` to `opencharts-api`
(`ghcr.io/blackcityskyline/ocd:latest`, built by `server-image.yml`). The API
keeps its SQLite data and master key in the `ocd-data` volume and has a
`256m` memory limit so in-container backups do not hit the old `96m` ceiling.
Static files are mounted read-only.

The same files are served on `http://<ip>:3001` and `https://<ip>:3443`. Use the
HTTPS URL for the clipboard: Copy image only works in a secure context. The
certificate is self-signed, so the browser warns once. Delete `deploy/certs/`
and re-run the script after a LAN address change; see `docs/OPERATIONS.md` §8.

## Secrets

The deployment build sets `VITE_ADAPTER=oanda` and `VITE_OCD=1`: market data
and the OANDA/cTrader credentials live in the server, not the browser bundle.
On the host, copy `deploy/.env.api.example` to `deploy/.env.api` (git-ignored,
mode 0600) and fill `OCD_PASSWORD` plus any feed credentials such as
`OANDA_TOKEN` and `OANDA_ACCOUNT_ID`. Never commit that file.

## Swap adapters

`VITE_ADAPTER=oanda` and `VITE_OCD=1` are set in `.github/workflows/deploy.yml`.
For the demo build, drop them and rebuild. The server's symbol list is
`OCD_SYMBOLS` in `deploy/.env.api` (see `deploy/.env.api.example`).

## Pulling upstream

`main` sits on top of upstream history, so upstream commits merge in normally:

```bash
git fetch upstream main
git merge upstream/main     # or: git rebase upstream/main
git push origin main        # CI rebuilds and republishes `deploy`
```

Expect conflicts only in the files this repo patches: `src/Root.tsx`,
`src/adapterChoice.ts`, `src/hyperliquid/compliance/csp.ts`,
`src/services/store.tsx`, `vite-env.d.ts`, `.env.example`, `public/_headers`.
`public/_headers` and `dist/` are generated — regenerate rather than hand-merge
(`public/_headers` from `buildHeadersFile()`).

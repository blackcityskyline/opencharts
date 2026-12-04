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

Pulls the source, fast-forwards `~/opencharts-site` to `deploy`, and (re)starts
the `nginx:alpine` container. Static files are mounted read-only, so a pull is
usually enough on its own.

The same files are served on `http://<ip>:3001` and `https://<ip>:3443`. Use the
HTTPS URL for the clipboard: Copy image only works in a secure context. The
certificate is self-signed, so the browser warns once. Delete `deploy/certs/`
and re-run the script after a LAN address change; see `docs/OPERATIONS.md` §8.

## Secrets

Repo → Settings → Secrets and variables → Actions:

- `OANDA_TOKEN` — practice token from <https://hub.oanda.com/tpa/personal_token>
- `OANDA_ACCOUNT_ID` — e.g. `101-004-41184509-001`

Both end up in the browser bundle by design (Vite bakes `VITE_*` at build time).
That is acceptable for a practice account only.

## Swap adapters

`VITE_ADAPTER=oanda` is set in the workflow. For demo data, drop that line and
rebuild. Default FX watchlist is `VITE_OANDA_SYMBOLS` (see the adapter).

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

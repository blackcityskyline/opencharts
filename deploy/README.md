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

Port `3001` must be free.

## Every deploy

```bash
~/opencharts/deploy/deploy.sh
```

Pulls the source, fast-forwards `~/opencharts-site` to `deploy`, and (re)starts
the `nginx:alpine` container. Static files are mounted read-only, so a pull is
usually enough on its own.

## Secrets

Repo → Settings → Secrets and variables → Actions:

- `OANDA_TOKEN` — practice token from <https://hub.oanda.com/tpa/personal_token>
- `OANDA_ACCOUNT_ID` — e.g. `101-004-41184509-001`

Both end up in the browser bundle by design (Vite bakes `VITE_*` at build time).
That is acceptable for a practice account only.

## Swap adapters

`VITE_ADAPTER=oanda` is set in the workflow. For demo data, drop that line and
rebuild. Default FX watchlist is `VITE_OANDA_SYMBOLS` (see the adapter).

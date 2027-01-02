# AGENTS.md

Fork of [dylanpersonguy/OpenCharts](https://github.com/dylanpersonguy/OpenCharts) (MIT) that
runs a private, self-hosted FX terminal against a live **OANDA v20 practice** feed.
Read `CONTRIBUTING.md` and `docs/ARCHITECTURE.md` first: they are upstream's, they are
accurate, and this file only adds what the fork changes.

Work arrives as roadmap steps through `scripts/agent-loop/loop.sh`; read
`docs/PIPELINE.md`. Under the runner you edit files only: no commits, no ticks.

## Commands

```bash
npm install
npm run dev                      # Vite, port 5173
npm run typecheck                # tsc --noEmit, strict
npm run lint                     # CI runs this with --max-warnings=0
npm run test                     # Vitest, all suites
npm run e2e:ocd                  # Playwright against a built ocd + temp DB
npm run build && npm run check:size
```

The gate is all four, in that order, plus `e2e:ocd` and `check:size`. A build that prints
`[100%]` is not a passing build; read the tail of the output. Bundle budget is
1250 KB raw / 380 KB gzip and `scripts/check-bundle-size.mjs` enforces it — do not
raise it without a reason written in the same commit.

`build` needs the OANDA env (see below). Without it the OANDA module still compiles,
it throws at runtime when it first fetches.

## Layout of the fork's own code

| Path | What |
|---|---|
| `examples/oanda-adapter/oanda-adapter.ts` | The whole feed: REST candles/instruments, streaming prices, paper-trading composition |
| `src/adapterChoice.ts`, `src/Root.tsx` | `VITE_ADAPTER=oanda` branch; adapter is lazy-loaded so the demo bundle stays small |
| `src/hyperliquid/compliance/csp.ts` | CSP builder; OANDA origins must stay in `connect-src` or the browser blocks every request |
| `src/services/store.tsx` (`loadSymbols`) | Falls back to a real instrument when the persisted symbol is absent from the feed |
| `src/lib/indicator-plugins/` | Indicator plugin contract, the eight upstream indicators, and the ported Trading Tools modules |
| `deploy/` | nginx config, compose file, `deploy.sh`, operations notes |
| `.github/workflows/deploy.yml` | Builds `dist/`, force-pushes it to the `deploy` branch |
| `src/__tests__/oanda-adapter.test.ts` | Guards symbol mapping, timestamp truncation and candle paging |

`docs/ARCHITECTURE.md` describes the adapter contract (`src/adapter/types.ts`) and how an
adapter plugs in. Do not patch the terminal to special-case OANDA; put behaviour in the
adapter or behind the adapter contract.

## Indicators are plugins

`src/lib/indicator-plugins/` replaces upstream's hard-coded switch. A plugin is
data plus one pure function; the renderer (`src/pages/trading/useIndicators.ts`)
knows nothing about any particular indicator.

```ts
const MY_INDICATOR = {
  id: "MY_INDICATOR",          // persisted in chart templates — never rename
  label: "My Indicator",
  pane: "overlay",             // "overlay" | "below" (own pane under the chart)
  color: "#2196f3",            // menu dot + primary series
  params: [
    { key: "length", label: "Length", kind: "number", default: 20, min: 1, max: 500 },
  ],
  compute(candles, params, ctx) {
    return {
      series: [{ key: "line", kind: "line", points, scale: "right", color: "#2196f3" }],
      // optional: levels (horizontal price lines), markers (arrows on the bars)
    };
  },
};
```

Append it to `INDICATOR_PLUGINS` in `registry.ts`. That is the whole change: the
union type, the toolbar menu, the settings form and the chart pick it up. Rules:

- `compute` is pure and runs on every candle change — keep it linear; no I/O, no
  state, no caching. Params arrive as numbers (`1`/`0` for booleans).
- `params` is the settings contract: the toolbar renders one control per entry
  (`number`, `boolean`, `select`), and `defaultParams` is derived from it. A
  plugin's defaults live in exactly one place.
- Points carry `time` in **seconds**, oldest first, and only for bars that have
  a value (no `NaN` padding).
- `overlay` series use `scale: "right"` and share the price pane. A `below`
  plugin gets its own pane and price scale; several series of one plugin share
  that pane, so they must use one `scale` id.
- One *instance* (id + params) per placed indicator, not one per type: the same
  plugin can be on the chart twice with different settings. Instances persist in
  `localStorage["oc_indicators"]`; templates store `indicatorSet` (type + params)
  and still read the legacy `indicators: string[]` field.
- The renderer reconciles panes and series only when the instance list or its
  params change, and pushes data on every tick; rebuilding per tick would
  reshuffle panes and discard the user's pane heights.
- Markers are drawn on the candle series for overlays and on the plugin's own
  first series for a `below` plugin, replaced wholesale each render.
- Table/box/segment drawing (Sessions, VP-OB, DWMY opens) needs a chart
  primitive, not a series — see `src/lib/chart-plugins/bands-indicator/` for the
  pattern (implement `ISeriesPrimitive` on top of `PluginBase`).

Ported from the user's Pine sources (`~/dev/me/tradingtools/tt.pine`, `tt2.pine`):
`TT_EMA` (ohlc4 EMA set), `TT_KC` (Keltner channels), `TT_FRACTALS` (pivot
detection with ST → IT → LT promotion), `TT_310` (3/10 oscillator) and
`TT_RSI_DIV` (RSI with regular/hidden divergence markers) in
`trading-tools.ts`. Each port keeps the Pine maths and defaults;
`src/__tests__/indicator-plugins.test.ts` pins the algorithms,
`indicator-render.test.tsx` pins the wiring. Still unported, because they need
chart primitives rather than series: Sessions, DWMY opens, PDWM high/low,
day-of-week labels, VP-OB, no-gap candles and the watermark.

## Rules that are not obvious

- **Candle paging.** OANDA rejects `from` + `to` together when the window holds more bars
  than `count` ("Maximum value for 'count' exceeded"). The chart pages backwards, so the
  adapter sends `to` + `count` and trims to `[fromMs, toMs)` itself. Never send both bounds.
  `src/__tests__/oanda-adapter.test.ts` fails if you do.
- **Timestamps are seconds.** OANDA returns RFC3339 with nanoseconds; `Date.parse`
  ignores all but three digits, so strip them (`toEpochSeconds`) or the chart renders
  bars tens of thousands of years in the future.
- **Instrument names.** OANDA uses `EUR_USD`. Symbols that do not follow the 6-letter rule
  (`XAU_USD`, `US30_USD`, `NAS100_USD`) need an entry in the adapter's `NON_FX` map.
  `VITE_OANDA_SYMBOLS` therefore takes the underscore form for those.
- **`getSymbols()` returns the whole tradable universe** — FX, metals, indices, commodities
  and bonds — grouped by `instrumentCategory()` and sorted FX first. `VITE_OANDA_SYMBOLS`
  (or the `createOandaMarketData(symbols)` argument) still pins an explicit list. A saved
  `BTCUSD` default is not in that universe; the store's fallback handles it. Keep that fallback.
- **CSP is generated.** `public/_headers` and `dist/_headers` come from `buildHeadersFile()`
  in `src/hyperliquid/compliance/csp.ts`; a unit test compares them byte for byte. Edit the
  builder and regenerate, never the generated file. A missing origin fails silently in the
  browser console only.
- **Tick size.** Do not compute `10 ** -decimals` for price increments: Node 20 in CI yields
  `0.00009999999999999999` for `10 ** -4`. `priceTickSize()` parses `1e-4` instead.
- **lightweight-charts is v5.** Series are created with `chart.addSeries(LineSeries, options, paneIndex)`;
  markers are a plugin (`createSeriesMarkers(series, markers).setMarkers(...)`), the data watermark is
  `createTextWatermark(chart.panes()[0], options)`, and primitive types are `IPrimitivePane*`. The old
  `addLineSeries` / `series.setMarkers` / `top-level watermark` APIs do not exist. Panes must be created
  with `chart.addPane(true)` and sized with `setStretchFactor` (ratios); `setHeight` reads the previous
  layout and squeezes earlier panes.
- **Pane layout happens in the draw loop.** A background/throttled tab does not composite, so panes stay
  invisible until a paint; verify in a visible window (or force a paint), not by DOM probe alone.
- **Environment is read at call time**, not captured in module constants, so tests can stub it
  (`vi.stubEnv`). Keep new config reads inside the function that uses them.
- **Vitest only collects `src/**/*.test.{ts,tsx}`.** Tests for `examples/**` live in
  `src/__tests__/` and import from `../../examples/...`. Do not widen `include`.
- Comments and identifiers in English, matching upstream. No new dependencies for something
  a few lines can do. Prettier/ESLint are the style, not opinion.

## Secrets

`VITE_*` values are baked into the public JS bundle. The OANDA token is a **practice** token
by design; a live token must never be put here.

- Never commit `.env.local` or a token. `.env.example` holds empty placeholders only.
- CI reads `OANDA_TOKEN` and `OANDA_ACCOUNT_ID` from repo Actions secrets.
- Rotate with `gh secret set OANDA_TOKEN --body '…'` (repo `blackcityskyline/opencharts`),
  then `gh workflow run deploy`.
- `gh` picks the wrong repo here when run inside the checkout (two remotes): always pass
  `-R blackcityskyline/opencharts`.

## Deploy

Topology: `main` is source, CI publishes `dist/` to the orphan `deploy` branch, the server
mirrors both and serves the files with a static nginx container. The server never runs npm —
it is a 1.6 GB AMD E1 box that also hosts Nextcloud (deliberately stopped) and Aurum.

```bash
# on the box ($OCD_HOST, the owner's own SSH account)
~/opencharts/deploy/deploy.sh
```

- Site: <http://$OCD_HOST:3001>, container `opencharts-web` (`nginx:1.27-alpine`), port 3001.
- API: `opencharts-api` (`ghcr.io/blackcityskyline/ocd:latest`, built by
  `server-image.yml`), internal port 8787, proxied by nginx as `/api/` and `/ws` on both
  3001 and 3443. Config in `deploy/.env.api` (git-ignored, template `.env.api.example`),
  data in the `ocd-data` volume. `deploy.sh` pulls both images.
- The one-command deploy backs up only for a pending migration, tags the previous image
  as `ghcr.io/blackcityskyline/ocd:rollback`, runs `ocd migrate-check`, rolls out, waits
  for health, smokes with a temporary user it removes, and prints ten summary lines. The
  API limit is `256m` so the in-container backup does not OOM.
- `~/opencharts` = `main`, `~/opencharts-site` = `deploy`. `deploy.sh` mirrors both branches
  with `reset --hard`; history is rewritten by upstream merges and CI force-pushes, so pull
  would fail on any second deploy.
- Do not stop or restart `aurum-*`, `navidrome`, or Nextcloud. Nextcloud is stopped on
  purpose (`unless-stopped`, so it stays down), and is restarted only on request:
  `docker compose -f ~/docker/nextcloud/docker-compose.yml start`.

Verify a deploy with the browser, not curl: `curl` returns 200 for an empty shell. The
browser console must show no CSP or CORS errors, and the header must show a live bid/ask.
`SMOKE_INSECURE=1 scripts/smoke.sh https://$OCD_HOST:3443 "$OCD_PASSWORD"` is the
mechanical half of that check (health, login, symbols, candles, a live tick, the kv
fan-out, the lockout) — see `docs/OPERATIONS.md` §9.

## Upstream

`main` sits on top of upstream history; `upstream` is a configured remote.

```bash
git fetch upstream main
git merge upstream/main          # expect conflicts only in the patched files
git push origin main             # CI rebuilds and republishes `deploy`
```

Conflicts land in: `src/Root.tsx`, `src/adapterChoice.ts`,
`src/hyperliquid/compliance/csp.ts`, `src/services/store.tsx`, `src/hyperliquid/symbols.ts`,
`vite-env.d.ts`, `.env.example`, `public/_headers`, and the `deploy/` directory.
Regenerate generated files; never hand-merge `dist/` or `public/_headers`.
Upstream's "Deploy demo" workflow is disabled — it needs their Cloudflare secrets.

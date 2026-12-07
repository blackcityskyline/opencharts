# Extensibility — plugins, scripts, API

Design reference (planner, 2026-12-07). `docs/INDICATOR_SDK.md` is the precise
indicator-script API; `docs/ROADMAP.md` section 30+ turns this into steps. Change
the design here first, then the steps.

## Goals

A TradingView-like terminal where the owner, his LLM agent **and other people**
can add indicators, tools and automations without touching the terminal's
source, and where nothing a third party ships can read the owner's data, move his
orders or call the network behind his back.

## Decisions

1. **Indicator language: plain JavaScript with a Pine-inspired SDK** (not Pine
   Script). Bar-by-bar execution, series with history, stateful `ta` functions,
   plots, drawings, alerts. Pine compatibility is not a goal: any Pine indicator
   is translated by an LLM and checked against the SDK's golden tests.
2. **Public plugins are untrusted.** The security boundary is the runtime, not
   code review: scripts run in an environment that has **no network, no DOM, no
   storage, no clock, no randomness** and hard limits (time, memory, object
   counts). Everything else goes through a small, versioned, permissioned host API.
3. **One runtime, two hosts.** The SDK runtime is pure TypeScript with no DOM and
   no Node APIs, bundled to one JS file. It runs (a) in a Web Worker inside a
   sandboxed iframe in the browser, and (b) later inside the Rust server on an
   embedded JS engine (QuickJS via `rquickjs`; to be validated by a spike, step
   30.11) so indicator alerts fire with every tab closed, from the same code.
4. **Scripts produce data, the host draws.** A script returns plots, levels,
   markers, boxes, lines, labels, background colours and alert events. It never
   gets a canvas or a DOM node. UI that plugins need (settings forms, panels) is
   declarative JSON rendered by the host. Arbitrary plugin DOM is out of scope.
5. **No marketplace yet.** Distribution is a package file / URL plus a git-hosted
   index later. Review happens in that index's pull requests; the sandbox is what
   protects the user when review fails.

## Layers

```
 plugin package (.ocplugin)  = manifest + scripts + assets, integrity-hashed
        │ install: consent screen lists permissions
        ▼
 host API v1 (permissioned)  = candles, inputs, storage(own namespace), alerts.emit
        ▼
 SDK runtime (pure TS)       = Series, ta, plots, drawings, alerts, limits
        ▼
 sandbox: browser Worker in a sandboxed opaque-origin iframe │ server QuickJS
```

### Browser sandbox (when plugins other than the owner's own are installed)

- `<iframe sandbox="allow-scripts">` (no `allow-same-origin`): an opaque origin, no
  cookies, requests carry `Origin: null` and are refused by the same-origin guard
  (29.2).
- The iframe document is served from `/sandbox/host.html` with
  `Content-Security-Policy: default-src 'none'; script-src 'self' 'unsafe-eval'
  blob:; worker-src blob:` set by nginx for that path, so even a compromised script
  cannot reach any host. The runtime Worker is created from a blob and inherits it.
- Host ⇄ iframe talk over `postMessage` with structured clone only; the host
  validates every message against a schema and caps sizes and rates.
- A script that exceeds its time budget is killed (`worker.terminate()`), marked
  failed on the chart and not run again until edited or re-enabled.

### Manifest (v1)

```json
{
  "manifestVersion": 1,
  "id": "acme.fvg-zones",
  "name": "FVG zones",
  "version": "1.2.0",
  "hostApi": "^1",
  "author": "Acme",
  "license": "MIT",
  "contributes": { "indicators": [{ "id": "fvg", "script": "scripts/fvg.js" }] },
  "permissions": ["candles.read"],
  "integrity": { "scripts/fvg.js": "sha256-…" }
}
```

Permissions v1: `candles.read` (the chart's symbol and the timeframes it requests
through `request`), `candles.read.other-symbols`, `alerts.emit`, `storage`
(a namespaced key-value area, quota-limited). No `network` permission exists in v1.
An indicator that needs nothing beyond candles declares only `candles.read`.

### Extension points (order of delivery)

1. **indicator** (SDK scripts) — delivered first.
2. **alert sink** (webhook / Telegram format templates), via the automation API.
3. **command** (palette entries that call the host API).
4. **panel** (declarative JSON UI).
5. **drawing tool** (declarative geometry + handles).
6. **data source** (adapter) — owner-only, never sandboxed plugins.

## Automation API (separate track, see ROADMAP section 32)

API tokens (scoped: `read`, `alerts`, `drawings`, `scripts`), an OpenAPI 3 document
served by `ocd`, CRUD for alerts and drawings, outgoing webhooks for alert events,
a server-sent-events stream of ticks, alerts and kv changes, and an `llms.txt`
describing it for agents.

## Not in v1

Strategies and backtesting inside scripts (the repo `edgebench` is the home for
that), plugin-placed orders, plugin network access, plugin-defined DOM, Pine
parsing, a hosted marketplace.

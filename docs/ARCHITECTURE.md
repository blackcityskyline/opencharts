# Architecture

OpenCharts is a terminal (charts, panels, order flow) that talks to a backend through one contract, the
`OpenChartsAdapter` in `src/adapter/types.ts`. The Hyperliquid broker is an adapter plus a small amount of UI
that appears only when that adapter is installed. Nothing in the terminal imports Hyperliquid code
statically, so the default demo bundle does not carry it.

## Module map

| Area | Files | Responsibility |
|---|---|---|
| Contract | `src/adapter/{types,registry,provider}.ts(x)` | The adapter interface, the module-level registry, and `<OpenChartsProvider>` (query cache, stream bridge, boot) |
| Terminal | `src/terminal/*`, `src/pages/trading/*` | Shared state (`TerminalProvider`), the default layout, and the panels |
| App root | `src/Root.tsx`, `src/adapterChoice.ts` | Picks demo, Binance or Hyperliquid from env; loads the last two lazily |
| Config and session | `hyperliquid/{config,session,types}.ts` | Network, builder code and fee clamp; the zustand session (address, agent key, status); shared types |
| Market data | `hyperliquid/{info,ws,symbols,marketData}.ts` | REST client with retry and cache, one WebSocket, market registry (core and HIP-3), the `MarketDataSource` |
| Trading | `hyperliquid/{exchange,orders,accountState,trading}.ts` | Order planning and signing, account reads and mappers, the `TradingGateway` with leverage controls |
| Wallet | `hyperliquid/wallet/*` | EIP-6963 discovery, connect and restore, agent-key approval, builder-fee approval, deposits and withdrawals |
| Onboarding UI | `hyperliquid/onboarding/*` | `ConnectButton`, `SetupDialog`, `DepositPanel`, `AccountBadge` |
| Fees | `hyperliquid/{fees,feeConfig}.ts` | Fee maths and disclosure text; the remote fee config and kill switch |
| Compliance | `hyperliquid/compliance/*` | `ComplianceGate` (geo, terms), `MarketRiskBadge` |
| Terminal UI | `hyperliquid/ui/*` | Shell, top bar, order ticket, watchlist, depth panel, market-hours note, pure models |
| Composition | `hyperliquid/adapter.ts` | `createHyperliquidAdapter()`: market data + trading + account-scoped storage |

## How the Hyperliquid UI plugs in

Shared panels call `isHyperliquidMode()` (`hyperliquid/ui/mode.ts`), which only checks the installed adapter's
name. When true they render the Hyperliquid variant, loaded with `React.lazy`:

- `OrderPanel` renders `HlOrderPanel`
- `WatchlistPanel` renders `HlWatchlist`
- `DOMPanel` renders `HlDepthPanel` (real `l2Book`, not the simulated ladder)
- `MarketClosedBanner` renders `HlMarketNotice`

`mode.ts` imports only the adapter registry and types, so referencing it from shared code costs almost nothing.
The Hyperliquid variants reach the adapter's extras (leverage controls, market registry, info client) through
the typed accessors `getHlTrading()`, `getHlRegistry()` and `getHlInfo()`.

## Data flow

```mermaid
flowchart LR
  subgraph Browser
    Root["Root.tsx<br/>(adapterChoice)"] --> App["HyperliquidApp (lazy)"]
    App --> Gate["ComplianceGate<br/>geo + terms"]
    Gate --> Prov["OpenChartsProvider"]
    Prov --> Shell["HyperliquidShell<br/>top bar, dialogs, fee banner"]
    Shell --> Term["Terminal<br/>chart, watchlist, ticket, tables"]

    Term -- "getSymbols / getCandles / subscribe" --> MD["marketData"]
    Term -- "placeOrder / close / cancel" --> TR["trading"]
    Term -- "get/set (drawings, templates)" --> ST["account storage<br/>hl:&lt;address&gt;:key"]

    Shell -- "connect / setup" --> W["wallet + onboarding"]
    W -- "address, agent, status" --> S[("hlSession store")]
    S -- "requireReady()" --> TR
    S -- "address scopes keys" --> ST
    S -- "address change" --> Sync["useAccountSync<br/>loadAccounts + invalidate"]
    Sync --> Term

    FC["feeConfig polling"] -- "kill switch, fee, message" --> Cfg["config.getBuilderParam"]
    Cfg --> TR
    FC -- "message" --> Shell
    TR -- "builder-fee rejected" --> Guard["guardBuilderFeeErrors"]
    Guard -- "needs-builder-approval + open dialog" --> S
  end

  MD -- "REST info + WS bbo/candle" --> HL[("Hyperliquid")]
  TR -- "signed with agent key<br/>(builder code on every order)" --> HL
  TR -- "WS user events / REST poll" --> HL
  W -- "approveAgent, approveBuilderFee,<br/>deposit (Arbitrum)" --> HL
```

### Order lifecycle

1. The ticket validates size (precision, $10 minimum unless reduce-only) and builds the order with leverage and
   margin mode.
2. Unless one-click applies, the confirmation dialog shows notional, margin, fee estimate for this order and for a
   round trip, and an isolated-margin liquidation estimate.
3. On confirm the ticket first makes the exchange's leverage match the ticket (`setLeverage`), then calls
   `placeOrder`. The gateway signs with the agent key and attaches the builder code.
4. If Hyperliquid rejects the builder fee (it was raised remotely beyond what the user approved),
   `guardBuilderFeeErrors` moves the session to `needs-builder-approval` and opens the "fee settings changed"
   dialog. This works for every order path, not just the ticket.
5. Fills and position changes arrive over the user WebSocket (or a REST poll when it cannot connect) and flow
   into the same stores the demo uses.

### Where state lives

| State | Where | Scope |
|---|---|---|
| Wallet address, agent key, status | `hlSession` (zustand) | Tab |
| Dialog intents (setup, deposit) | `useHlUi` (zustand) | Tab |
| Drawings, chart templates, journal | `StorageDriver` from the adapter, keys `hl:<address or anon>:<key>` | Follows the account |
| Favourites, panel sizes, sound | `safe-storage` directly | Device |
| Terms acceptance | compliance module | Device |

## Notes and limits

- The account id is the wallet address. `useAccountSync` reloads accounts when it changes and clears them on
  disconnect. Storage keys are resolved on every call, but a mounted chart keeps what it already loaded until
  it next reads, so switching wallets mid-session is best finished with a reload.
- Platform-fee amounts shown in the ticket are estimates from the configured rate and Hyperliquid's base tier;
  the user's actual tier and HIP-3 fee scale can differ.
- The market-hours note is a hint with fixed UTC windows and no holiday calendar; see `ui/marketHours.ts`.

## Review log (trading / orders / exchange / accountState)

- Leverage is never changed on a guess: failed position or `activeAssetData` reads skip the default; an isolated setting is never flipped to cross; explicit leverage under a position applies within the same margin mode and refuses a mode switch.
- `builderField` lowercases/validates the builder address and floors/caps `f` at 100 for every order-creating path.
- `closeAllPositions` reads every dex strictly (a flaky HIP-3 dex fails the call instead of leaving positions open); close actions are de-duplicated while in flight.
- `cancelAllOrders` tolerates already-gone orders per chunk. Recovered fills no longer report the slippage bound as the average price.
- Live sync: REST snapshots are ordered against websocket pushes (stale ones dropped); a dex missing for one tick no longer emits `position.closed`.
- Unified accounts (verified live via `userAbstraction`): equity/free margin come from spot USDC + unrealised PnL and `tokenToAvailableAfterMaintenance`, not the near-empty perp slice. PortfolioMargin is not modelled.
- `TradeError.code === "builder-fee-unapproved"` is set from the raw HL text before humanising; use `isBuilderFeeUnapprovedError`.
- Known limitation: the SDK `modify` action has no `builder` field, so modified orders carry no builder fee.

## Crate boundaries (rule, 2026-12-14)

- **`oc-core`** holds every piece of logic that needs no input or output: calculations, rules, state machines, formats,
  parsers, the stepping engine, sizing, cost models, limits, statistics. It takes time, randomness and data **as
  arguments**; it never reads a clock, a file, a socket or a database. It must build for `wasm32` (step 56.12 needs this).
  Allowed dependencies are listed in `server/crates/oc-core/ALLOWED_DEPS` and a test fails on any other.
- **`ocd`** wires `oc-core` to the world: HTTP and WebSocket, SQLite, the clock, files, network clients, the secrets store,
  process lifetime. A function in `ocd` that does arithmetic or applies a rule without touching the outside is in the wrong
  place and moves to `oc-core` when the module is next touched (and in the batches of section 67).
- **`ocd-cli`** is a thin client of `ocd`'s API plus the offline tools (backup, history import); no business rules.
- When a roadmap step names a crate for its logic it names `oc-core`; the step's wiring part names `ocd`.

### Current server tree after 67.4 and 67.5

```text
server/crates/oc-core/src/          pure modules, 38 files, 16 877 lines
  agent.rs alerts.rs backtest.rs binance.rs broker.rs bybit.rs calendar.rs candles.rs
  costs.rs ctrader.rs experiments.rs gateway.rs indicators.rs journal.rs journal_export.rs
  journal_import.rs journal_settings.rs journal_stats.rs journal_view.rs lab.rs lib.rs
  manage.rs mcp.rs mcp_prompts.rs mcp_resources.rs notifier.rs oanda.rs pricing.rs
  robustness.rs scripts.rs sessions.rs sizing.rs source.rs stats.rs stepper.rs
  tradeplan.rs trading.rs venue.rs
server/crates/ocd/src/             wiring modules, 67 files, 50 065 lines
  accounts.rs agents.rs agent_trade.rs alerts.rs api_tokens.rs archive.rs audit.rs auth.rs
  backtest.rs backup.rs binance.rs broker.rs bybit.rs calendar.rs candles.rs capabilities.rs
  captures.rs config.rs costs.rs ctrader.rs ctrader_broker.rs db.rs experiments.rs fixture.rs
  gateway_broker.rs journal.rs journal_api.rs journal_attachments.rs journal_export.rs
  journal_import.rs kv.rs lab.rs lab_api.rs lib.rs liveness.rs main.rs manager.rs market.rs
  mcp.rs mcp_prompts.rs mcp_resources.rs net.rs notifier.rs oanda.rs oauth.rs openapi.rs
  paper.rs pricing.rs proxies.rs reconcile.rs robustness.rs scripts.rs secrets.rs sessions.rs
  settings.rs source.rs sources.rs stats.rs stats_registry.rs trading.rs trading_api.rs
  ui_bridge.rs users.rs venue.rs webpush.rs wiring.rs ws.rs
```

At the end of 67.5 the Rust server source split is **16 877 / 66 942 lines = 25.21%** in `oc-core`
(18.26%, 12 171 / 66 656, before the section 67 moves). `ALLOWED_DEPS` is unchanged
(`serde`, `serde_json`, `chrono`, `chrono-tz`); `cargo build -p oc-core --target
wasm32-unknown-unknown` succeeds; the OpenAPI golden snapshot and fixtures are unchanged. `ocd` keeps
the HTTP/WebSocket/route handlers, SQLite queries, network clients, clock reads and filesystem access;
the shared pure modules above are reached through re-exports so public routes and crate APIs stay put.

import { lazy, Suspense, useEffect, useState } from "react";
import { settingsSync, SETTINGS_BOOTSTRAP } from "./lib/settings-sync.ts";
import { reloadKeymap } from "./lib/commands.ts";
import { createDemoAdapter } from "./adapter/demo.ts";
import { OpenChartsProvider } from "./adapter/provider.tsx";
import type { OpenChartsAdapter } from "./adapter/types.ts";
import { chooseAdapter } from "./adapterChoice.ts";
import { OcdLoginGate } from "./ocd/LoginGate.tsx";
import { Terminal } from "./terminal/Terminal.tsx";

/**
 * The hosted app's root.
 *
 * Deliberately what an integrator would write: install an adapter, render the
 * terminal. Everything else — query cache, market-data stream, notifications,
 * error boundary — comes from `<OpenChartsProvider>`.
 *
 * Which backend runs is chosen at build time:
 *  - `VITE_ADAPTER=hyperliquid`, or no `VITE_ADAPTER` with `VITE_HL_BUILDER_ADDRESS`
 *    set: the Hyperliquid broker (live markets, real wallet, real orders).
 *  - `VITE_ADAPTER=binance`: the live-market-data example from examples/binance-adapter.
 *  - `VITE_ADAPTER=oanda`: the live OANDA v20 FX example from examples/oanda-adapter.
 *  - `VITE_ADAPTER=demo`, or nothing configured: the bundled demo data.
 *
 * `VITE_OCD=1` (OANDA mode only) replaces the browser OANDA adapter with the
 * one that talks to ocd: market data through `/api` + `/ws`, drawings through
 * the server, and the terminal gated behind the ocd login. The OANDA token is
 * no longer part of that build.
 *
 * The Hyperliquid, Binance and OANDA code is loaded lazily, so none of it
 * reaches the default (demo) bundle.
 */

const choice = chooseAdapter(import.meta.env);
const wantsOcd = import.meta.env.VITE_OCD === "1";
const ocdBaseUrl = import.meta.env.VITE_OCD_URL?.trim() ?? "";

const HyperliquidApp = lazy(() => import("./hyperliquid/ui/HyperliquidApp.tsx"));

function Loading() {
  return (
    <div className="flex h-full w-full items-center justify-center text-xs text-muted-foreground">
      Loading…
    </div>
  );
}

function BinanceOrDemo() {
  const wantsBinance = choice === "binance";
  const wantsOanda = choice === "oanda";
  const wantsLive = wantsBinance || wantsOanda || wantsOcd;
  const [adapter, setAdapter] = useState<OpenChartsAdapter | null>(() =>
    wantsLive ? null : createDemoAdapter(),
  );
  const [loadError, setLoadError] = useState<string | null>(null);

  // 69.5: in OCD mode the terminal's settings sync to the account; the
  // bootstrap imports legacy local values once and refreshes from the
  // server (offline it stands on the cache). Other adapters have no store.
  useEffect(() => {
    settingsSync.setEnabled(wantsOcd);
    if (wantsOcd) {
      void settingsSync.bootstrap(SETTINGS_BOOTSTRAP).then(() => reloadKeymap());
    }
  }, []);

  useEffect(() => {
    if (!wantsLive) return;
    const loading = wantsOcd
      ? import("../examples/ocd-adapter/ocd-adapter.ts").then(({ createOcdPaperAdapter }) =>
          createOcdPaperAdapter(ocdBaseUrl),
        )
      : wantsOanda
        ? import("../examples/oanda-adapter/oanda-adapter.ts").then(({ createOandaPaperAdapter }) =>
            createOandaPaperAdapter(),
          )
        : import("../examples/binance-adapter/binance-adapter.ts").then(
            ({ createBinancePaperAdapter }) => createBinancePaperAdapter(),
          );
    loading
      .then(setAdapter)
      .catch((err: unknown) => {
        console.error("[opencharts] failed to load the live adapter", err);
        // 77.1: the ocd build never falls back to the browser demo engine.
        if (wantsOcd) {
          setLoadError(err instanceof Error ? err.message : String(err));
          return;
        }
        setAdapter(createDemoAdapter());
      });
  }, [wantsBinance, wantsOanda, wantsLive]);

  if (!adapter) {
    return loadError ? (
      <div role="alert" className="flex h-full w-full items-center justify-center p-6 text-xs text-destructive">
        The server-backed adapter failed to load: {loadError}
      </div>
    ) : null;
  }
  return (
    <OpenChartsProvider adapter={adapter}>
      <Terminal />
    </OpenChartsProvider>
  );
}

export function Root() {
  if (choice === "hyperliquid") {
    return (
      <Suspense fallback={<Loading />}>
        <HyperliquidApp />
      </Suspense>
    );
  }
  // The gate sits outside the provider: the provider boots by calling
  // `/api/symbols`, which is 401 without a session. `/api/me` decides first,
  // then the adapter is created and the terminal mounts.
  if (wantsOcd) {
    return (
      <OcdLoginGate baseUrl={ocdBaseUrl}>
        <BinanceOrDemo />
      </OcdLoginGate>
    );
  }
  return <BinanceOrDemo />;
}

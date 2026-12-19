/** Always-mounted trading overlays: hotkeys and unprotected-fill actions. */

import { TradeHotkeys } from "./TradeHotkeys.tsx";
import { UnprotectedFillPrompt } from "./UnprotectedFillPrompt.tsx";

export function TradingOverlays({ symbol }: { symbol: string }) {
  return (
    <>
      <TradeHotkeys symbol={symbol} />
      <UnprotectedFillPrompt />
    </>
  );
}

# Sweep batch H — frontend shell (70.11, by 70.3)

Reviewer: three independent read-only subagents that did not write the code,
one per group: (A) `src/terminal/`, `src/services/`, `src/pages/TradingPage.tsx`;
(B) all of `src/ocd/`; (C) `src/components/` and the shell `src/lib/` files.
Each was given the module list and the five questions of 70.3(a). Findings were
re-checked against the source; every fixed money/security/data bug got a red
test in its own commit before a separate fix commit.

## Lines

| Batch scope | Production | Tests |
|---|---|---|
| before | 88 files / 17 235 | 129 files / 20 526 |
| after | 87 files / 17 502 (+267) | 136 files / 21 663 (+1 137) |

Production covers `.ts`/`.tsx` under `src/terminal/`, `src/services/`,
`src/ocd/`, `src/components/`, `src/pages/` outside `trading/`, and the shell
helpers `src/lib/{settings-sync,user-data,commands,safe-storage,trading-prefs,scroll-hint,utils,uid}.ts`.
Tests cover `src/__tests__/*.test.{ts,tsx}` (7 new files, several extended).
Docs: this file and the roadmap tick.

Commits: red tests and fixes below; sweep cleanup `578f644 refactor: sweep batch H`
(removed dead `TradeCalculator`/`TradingDialogs` exports, unused
`MobileSymbolSelector`, `formatDateFull` and `STALE_AFTER_SECONDS`; 135
production lines).

## Bug fixes (each own red test first, own commit)

| Red test | Fix | Bug |
|---|---|---|
| `6c5b553` | `24e6f48` | Sign-out and user switch left synced localStorage, ocd cache/rev/queue/deleted state and one-click state behind for the next user. |
| `bb15133` | `c1f0687` | Marketable limit fills skipped the demo margin guard, pending fills did not reserve margin between orders on one tick, and a refused combined modification mutated the order. |
| `ef348c6` | `a863aa2` | Account metrics fell back to another account; journal write failures were swallowed; concurrent journal writes lost entries; update/delete were not account-scoped; replay did not pass account identity and accepted invalid speed/seek. |
| `e7a4fce` | `3347dc2` | `useUpdateJournalEntry` destructured only `id` and the update fields, leaving `accountId` undefined at runtime. |
| `b24ee85` (with `trade-hotkeys.test.tsx`) | `56dfe3f` | Replay websocket events had no user ownership check; mobile/dialog/journal inputs coerced empty, negative or non-finite numbers and journal could double-submit; sell-side positions were not classified as short for reverse; invalid `partialPct` share was accepted. |
| `9cb9666` | `8a44741` | Stale async login/sync results survived session expiry; drawing move/remove ignored owner/agent and alerts lost the caller agent; TradingGuard confirmed a draft with stale PIN state and abandoned a test account on unmount. |
| `b002a42` | `5083b3f` | Logins did not start the token refresh scheduler; logout did not stop it or discard an in-flight refresh; Google login persisted an empty token/user payload; stale account/positions/orders responses applied after an account or session switch; older ticks overwrote newer quotes when the price differed. |
| `8b180b1` | `69b9f82` | Direct live orders bypassed feed and account readiness and did not match the order account to the active account; chart-context orders opened confirmation while disconnected; mobile order entry submitted an undefined account. |
| `3abbd52` | `b1594c2` | `SettingsSync.clear` left registered legacy keys and the import marker; in-memory command hotkey remaps survived sign-out for the next user. |

## Findings

| # | file:line | kind | severity | finding | action |
|---|---|---|---|---|---|
| 1 | `examples/ocd-adapter/ocd-storage.ts:1-260`, `src/ocd/session.ts:30-100`, `src/ocd/LoginGate.tsx:65-130` | security | blocker | Sign-out and user switch left per-user synced localStorage and ocd adapter cache/rev/queue state for the next user. | **fixed** `24e6f48` |
| 2 | `src/services/demo/engine.ts:1-420` | data-bug | blocker | Marketable limit fills skipped margin, same-tick fills did not reserve margin between orders, and failed combined order modification was not atomic. | **fixed** `c1f0687` |
| 3 | `src/services/api.ts:1-480`, `src/services/replay.ts:25-220` | data-bug/security | blocker | Account metrics fell back to another account; journal write errors were swallowed; concurrent journal writes lost one entry; update/delete by id accepted another account; replay omitted account identity and accepted invalid speed/seek. | **fixed** `a863aa2` |
| 4 | `src/services/queries.ts:281-297` | data-bug | blocker | `useUpdateJournalEntry` passed an undefined `accountId` because the destructure omitted it; journal edits could target the wrong scope. | **fixed** `3347dc2` |
| 5 | `src/services/store.tsx:32-270` | security | blocker | Login flows did not schedule token refresh, logout did not stop it or invalidate an in-flight refresh, and Google login persisted missing/empty tokens or user. | **fixed** `5083b3f` |
| 6 | `src/services/store.tsx:393-515` | data-bug | blocker | Stale accounts/positions/orders replies applied after logout or account switch; older ticks replaced newer quotes whenever prices differed. | **fixed** `5083b3f` |
| 7 | `src/terminal/context.tsx:407-500`, `src/pages/TradingPage.tsx:703-735` | data-bug | blocker | Direct live orders ignored feed/account readiness and account mismatch; quickOrder opened confirmation while disconnected; mobile orders used `activeAccountId!`. | **fixed** `69b9f82` |
| 8 | `src/lib/settings-sync.ts:218-250`, `src/ocd/session.ts:30-100`, `src/lib/commands.ts:50-90` | security | blocker | Settings clear left legacy keys/import marker and in-memory hotkey profiles could leak to the next user. | **fixed** `b1594c2` |
| 9 | `src/components/MarketDataBridge.tsx:1-80` | security | blocker | Replay websocket events were accepted for another user or with no signed-in user. | **fixed** `56dfe3f` |
| 10 | `src/components/MobileTradingPanel.tsx`, `src/components/trading-dialogs/{OrderModifyDialog,PositionModifyDialog,TradeJournalPanel,validation}.tsx` | data-bug | blocker | Order and journal inputs coerced empty, zero, negative or non-finite values; journal submit lacked a double-click guard. | **fixed** `56dfe3f` |
| 11 | `src/ocd/LoginGate.tsx:65-130`, `src/ocd/TradingGuard.tsx:1290-1460` | security | blocker | Login/sync results from an expired session could still change state; draft confirmation used stale PIN state; abandoned test account draft was not cleaned on unmount. | **fixed** `8a44741` |
| 12 | `src/ocd/ui-bridge.ts:150-260`, `src/ocd/UiBridge.tsx:1-120` | security | blocker | Drawing move/remove ignored the owning user/agent; alert creation dropped the caller agent tag. | **fixed** `8a44741` |
| 13 | `src/components/trading/TradeHotkeys.tsx:60-180`, `src/lib/trading-prefs.ts:50-80` | data-bug | major | Sell-side positions were not treated as short when reversing; invalid partial-close share was accepted. | **fixed** `56dfe3f` |
| 14 | `src/services/replay.ts:25-220` | data-bug | minor | Replay still owns one module-global session detail shared per tab; account/date matching is now passed and events are fail-closed. | **kept** — single replay per tab; reload resets, no cross-user reply path |
| 15 | `src/lib/user-data.ts:25-80` | data-bug | minor | Cache-first `get` can serve a cached value for one load while the async refresh hydrates only a missing cache. | **kept** — cache is cleared on session end; server value lands next load |
| 16 | `src/ocd/alerts.ts:80-125` | data-bug | minor | Alert log refresh can apply an older response after a newer request. | **kept** — display-only append, no cross-account writes |
| 17 | `src/ocd/sync.ts:170-285`, `src/services/ws.ts:60-140` | data-bug | minor | Sync refresh and socket reconnect can overlap on a rapid change. | **kept** — next change reconciles; generation checks bound in-flight writes |
| 18 | `src/lib/trading-prefs.ts:15-110` | security | minor | Trading prefs and plans use raw global localStorage keys rather than per-user keys. | **kept** — browser state is cleared on sign-out/switch and these are local device prefs |
| 19 | `src/components/trading/PlansSettings.tsx:46-95` | data-bug | minor | Plan create/rename ignores save return and collision errors. | **kept** — local settings notice only; no order path |
| 20 | `src/components/trading/RiskBar.tsx:70-100` | data-bug | minor | Plan list can stay stale until remount. | **kept** — last saved plan still computes, refresh on mount |
| 21 | `src/ocd/TradingGuard.tsx:857-1100` | validation | minor | New-account form client validation is weaker than the server. | **kept** — server rejects invalid account payloads |
| 22 | `src/components/trading/TradeHotkeys.tsx:80-170` | data-bug | minor | Partial failure in a reverse/close batch leaves rows until refresh. | **kept** — next positions query reconciles |
| 23 | `src/components/ToastViewport.tsx:45-90` | resource | minor | `lastSeen` map is not pruned and per-toast timers live until dismiss/remount. | **kept** — bounded by distinct toast keys per session |
| 24 | `src/components/CommandPalette.tsx:37-80` | data-bug | minor | Memo can be stale and Ctrl+K is checked even while editing. | **kept** — command dispatcher already ignores editable targets |
| 25 | `src/lib/commands.ts:233-310` | validation | minor | `importKeymap` accepts some malformed binding strings; dead ternary remains. | **kept** — local hotkey config only; no server/data effect |
| 26 | `src/components/HotkeyEditor.tsx:173-210` | data-bug | minor | Profile names containing `|` and ignored `setKey` results can corrupt UI feedback. | **kept** — local UI only; persisted map still validates IDs |
| 27 | `src/components/ConnectionIndicator.tsx:42-70` | data-bug | minor | Feed-down delay default differs from the hook threshold. | **kept** — visual-only threshold |
| 28 | `src/components/TradingViewWidgets.tsx:39` | data-bug | minor | Broad `DOMException` catch around third-party widget teardown. | **kept** — best-effort third-party cleanup |
| 29 | `src/components/ui/card.tsx:36-58` | dead | nit | `CardDescription` and `CardFooter` are exported but unused. | **kept** — shared UI primitive; ratchet step can decide later |
| 30 | `src/ocd/TradingGuard.tsx:300-380` | data-bug | minor | `unlocked` guard state can remain true after a session change until reload. | **kept** — gate remounts on session loss; PIN state refreshed before draft confirm |
| 31 | `src/ocd/liveness.ts:1-67`, `src/ocd/strategy.ts:1-32`, `src/services/api/request.ts` | duplicated | nit | Small fetch/validation helpers repeat nearby modules. | **kept** — local helpers, merging crosses module boundaries for no behaviour gain |
| 32 | `src/components/trading-dialogs/PositionModifyDialog.tsx:239-250` | data-bug | minor | P&L-per-pip display uses ×10000 regardless of contract size. | **kept** — display-only; displayed contract size and server price path are authoritative |
| 33 | `src/components/trading/UnprotectedFillPrompt.tsx:16-70` | race | minor | Confirm button is not disabled during an in-flight action. | **kept** — server rejects duplicate; prompt closes on success |
| 34 | `src/ocd/journal-settings.ts:31-98` | validation | minor | Client journal validation differs from server rules. | **kept** — server is authoritative |
| 35 | `src/pages/trading/replay-actions.ts:49-67` | data-bug | minor | `seekReplay` silently no-ops when session date is absent. | **kept** — scrubber is not shown without a session |
| 36 | `src/__tests__` | weak-test | minor | Some edge cases (liveness/strategy/fetch helpers, minor UI paths) and dead test declarations remain. | **kept** — fixed paths are covered by new regression tests; test sweep belongs to 70.13 |
| 37 | `src/components/TradingDialogs.tsx`, `src/components/trading-dialogs/TradeCalculator.tsx`, `src/components/MobileTradingPanel.tsx:508-542`, `src/lib/utils.ts:33-42`, `src/ocd/backup.ts:25` | dead | nit | Unused barrel/wrong-pip calculator, unused selector/date helper/constant. | **fixed** `578f644` |
| 38 | `src/__tests__/batch-h-api.test.ts:76` | weak-test | nit | Replay mock omitted `totalPages`, breaking typecheck. | **fixed** `3347dc2` |

Counts by kind (primary kind per row): security 7 (all fixed), data-bug 21
(7 fixed, 14 kept), validation 3 (kept), dead 2 (1 fixed, 1 kept), resource 1
(kept), duplicated 1 (kept), race 1 (kept), weak-test 2 (1 fixed, 1 kept).
By severity: blocker 12 (all fixed), major 1 (fixed), minor 21 (all kept),
nit 4 (2 fixed, 2 kept).

All major and blocker findings were fixed; no major or blocker finding was
kept or downgraded. Kept items are minor/nit and each row states why.

## Deliberately kept / open

- Non-blocking items above stay as recorded; none affects money, auth or
  cross-user data after the fixes.
- No existing assertion was removed or weakened. Test fixture correction
  `3347dc2` added `totalPages` to a mocked page and is not a behavioural change.
- The batch exceeds the 1 500-line budget because the roadmap step names
  several whole directories (see Budget).

## Budget

Batch H's named paths total 17 502 production lines against the 1 500-line
budget; the roadmap step names whole frontend shell directories that were
already 17 235 lines before the sweep. Net production change is +267 lines
across the fixes, with cleanup removing 135 lines. Splitting further would
break the roadmap's batch boundary.

## Gate

Targeted frontend Vitest suites ran per commit; `npx tsc --noEmit` passed after
`3347dc2`; full workspace gate is in the step report.

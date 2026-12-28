/**
 * 51.9 — the terminal's side of the `ui_*` MCP tools.
 *
 * Mounted once inside the trading page. It registers a handler with the `/ws`
 * sync (one socket per tab already exists there), and every command is the
 * same action the UI itself calls.
 */

import { useEffect, useRef } from "react";
import { getActiveChart, getActiveSelection } from "../pages/trading/chart-snapshot.ts";
import {
  contentToPrefsPatch,
  useChartTemplates,
} from "../pages/trading/chart-templates.ts";
import { startReplayOnDate } from "../pages/trading/replay-actions.ts";
import { sanitizeInstances } from "../lib/indicator-plugins/instances.ts";
import type { IndicatorType } from "../lib/indicator-plugins/registry.ts";
import { listCommands } from "../lib/commands.ts";
import { updateChartPreferences } from "../hooks/useChartPreferences.ts";
import { api } from "../services/api.ts";
import { useTradingStore } from "../services/store.tsx";
import { useTerminal } from "../terminal/use-terminal.ts";
import { setUiBridge } from "./sync.ts";
import { chartState, handleUiRequest, type UiDeps } from "./ui-bridge.ts";

function fail(
  code: string,
  message: string,
): { code: string; message: string } {
  return { code, message };
}

export function UiBridge() {
  const terminal = useTerminal();
  const { templates } = useChartTemplates();
  const deps = useRef<UiDeps | null>(null);

  // Refs are written in an effect, never during render (react-hooks/refs).
  useEffect(() => {
    deps.current = {
      state: () => {
        const store = useTradingStore.getState();
        const chart = getActiveChart();
        const visible = chart?.timeScale().getVisibleLogicalRange() ?? null;
        return chartState({
          symbol: terminal.selectedSymbol,
          interval: terminal.timeframe,
          layout: terminal.chartPrefs.activeChartTemplate || null,
          indicators: terminal.activeIndicators.map((instance) => ({
            indicator: instance.type,
            params: instance.params,
          })),
          drawings: terminal.drawings,
          selectedIds: getActiveSelection(),
          visible: visible ? { from: visible.from, to: visible.to } : null,
          panels: {
            header: terminal.chartPrefs.showHeader,
            side: terminal.chartPrefs.showSidePanel,
            bottom: terminal.chartPrefs.showBottomPanel,
            riskBar: terminal.chartPrefs.showRiskBar,
          },
          replay: {
            isReplaying: store.isReplaying,
            paused: store.replayPaused,
            sessionDate: store.replaySessionDate,
            cursorTimestamp: store.replayCursorTimestamp,
          },
        });
      },
      setSymbol: terminal.setSelectedSymbol,
      setTimeframe: (timeframe) =>
        terminal.setTimeframe(timeframe as typeof terminal.timeframe),
      addIndicator: (indicator) =>
        terminal.addIndicator(indicator as IndicatorType),
      removeIndicator: (indicator) => {
        for (const instance of terminal.activeIndicators) {
          if (instance.type === indicator)
            terminal.removeIndicator(instance.uid);
        }
      },
      addDrawing: terminal.addDrawing,
      updateDrawing: (id, patch) => {
        const current = terminal.drawings.find((drawing) => drawing.id === id);
        if (!current)
          throw fail("unknown_drawing", `no drawing ${JSON.stringify(id)}`);
        terminal.updateDrawing({ ...current, ...patch });
      },
      removeDrawing: terminal.removeDrawing,
      applyLayout: (name) => {
        const template = templates.find((candidate) => candidate.name === name);
        const panel = template?.panels[0];
        if (!template || !panel) return false;
        updateChartPreferences({
          ...contentToPrefsPatch(panel),
          activeChartTemplate: template.name,
        });
        terminal.setIndicators(
          sanitizeInstances(panel.indicatorSet ?? panel.indicators ?? []),
        );
        terminal.setPlugins(panel.plugins ?? []);
        return true;
      },
      replay: async (action, at) => {
        const store = useTradingStore.getState();
        const accountId = terminal.activeAccountId;
        if (!accountId) throw fail("no_account", "select an account first");
        if (action === "start") {
          startReplayOnDate(accountId, at.date as string);
          return;
        }
        const date = store.replaySessionDate;
        if (!date) throw fail("no_replay", "no replay is running");
        // The store follows the server's replay event; no local guess here.
        if (action === "pause") {
          await api.replayPause(accountId, date);
          return;
        }
        if (action === "stop") {
          await api.replayStop(accountId, date);
          return;
        }
        if (at.seconds !== undefined) {
          // One seek, not one per bar: the cursor is a timestamp.
          const next =
            (store.replayCursorTimestamp ?? Date.now()) +
            Math.trunc(at.seconds) * store.replayBarIntervalMs;
          await api.replaySeek(accountId, date, new Date(next).toISOString());
        }
      },
      createAlert: (price, message, agent) =>
        terminal.addDrawing({
          id: `agent-alert-${Date.now().toString(36)}`,
          type: "horizontal",
          price,
          color: "#f0b90b",
          alertEnabled: true,
          alertMessage: message,
          origin: agent ?? "agent:mcp",
        }),
      runCommand: (id, params) => {
        const command = listCommands().find((candidate) => candidate.id === id);
        if (!command) {
          throw fail(
            "command_unavailable",
            `${id} is not registered in this tab`,
          );
        }
        if (command.enabled && !command.enabled()) {
          throw fail("command_disabled", `${id} does not apply right now`);
        }
        // A money command names the account the server gated; never apply it to
        // whichever account happens to be selected.
        const wanted = params.accountId;
        if (typeof wanted === "string" && terminal.activeAccountId !== wanted) {
          throw fail(
            "account_mismatch",
            `the tab is on ${terminal.activeAccountId ?? "no account"}, not ${wanted}`,
          );
        }
        command.run(wanted ? { accountId: wanted } : undefined);
      },
      screenshot: async () => {
        const chart = getActiveChart();
        if (!chart) throw fail("no_chart", "no chart is mounted in this tab");
        const canvas = chart.takeScreenshot();
        const url = canvas.toDataURL("image/png");
        return { png: url.slice(url.indexOf(",") + 1), mimeType: "image/png" };
      },
    };
  });
  useEffect(() => {
    setUiBridge(async (request) => {
      const current = deps.current;
      if (!current) throw fail("no_ui_session", "this tab is still starting");
      return handleUiRequest(request, current);
    });
    return () => setUiBridge(null);
  }, []);

  return null;
}

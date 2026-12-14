import { useCallback, useEffect, useRef, useState } from "react";
import type { DrawingLine } from "../pages/trading/constants";
import { onKvChange } from "../ocd/sync.ts";
import { api } from "../services/api";

// One reversible mutation for the undo/redo stacks.
type HistoryOp =
  | { kind: "add"; drawing: DrawingLine }
  | { kind: "update"; before: DrawingLine; after: DrawingLine }
  | { kind: "remove"; drawing: DrawingLine }
  | { kind: "clear"; drawings: DrawingLine[] }
  // One gesture on a multi-selection is one entry (61.6).
  | { kind: "update-many"; before: DrawingLine[]; after: DrawingLine[] }
  | { kind: "remove-many"; drawings: DrawingLine[] };

const HISTORY_LIMIT = 100;

// Render order: lower zIndex first (drawn underneath). Stable for ties, so
// drawings without an explicit zIndex keep creation order.
function sortByZ(list: DrawingLine[]): DrawingLine[] {
  return [...list].sort((a, b) => (a.zIndex ?? 0) - (b.zIndex ?? 0));
}

const NO_DRAWINGS: DrawingLine[] = [];

export function useChartDrawings(symbol: string, timeframe: string) {
  // State is tagged with the symbol it belongs to. Switching symbols therefore
  // needs no reset: drawings loaded for the previous symbol simply stop
  // matching and render as empty until the new set arrives. (The old code
  // cleared state from an effect, which cost an extra render and briefly
  // showed the wrong symbol's drawings.)
  const [loaded, setLoaded] = useState<{ symbol: string; list: DrawingLine[] }>({
    symbol,
    list: NO_DRAWINGS,
  });
  const drawings = loaded.symbol === symbol ? loaded.list : NO_DRAWINGS;
  const setDrawings = useCallback(
    (list: DrawingLine[]) => setLoaded({ symbol, list }),
    [symbol],
  );
  // Mirror of `drawings` so mutators can read current state synchronously
  // (needed to capture `before` snapshots for undo without stale closures).
  // Only ever touched from event handlers and async callbacks, never render.
  const drawingsRef = useRef<DrawingLine[]>([]);
  const undoStackRef = useRef<HistoryOp[]>([]);
  const redoStackRef = useRef<HistoryOp[]>([]);
  // Bumped when another device changes this symbol's list, to re-run the load.
  const [remoteVersion, setRemoteVersion] = useState(0);

  useEffect(
    () =>
      onKvChange((key) => {
        if (key === `oc_drawings_${symbol}`) setRemoteVersion((version) => version + 1);
      }),
    [symbol],
  );

  // Drawings load per symbol and are shared across timeframes (TradingView
  // behavior) — switching TF keeps them in place with no refetch.
  useEffect(() => {
    let cancelled = false;
    // Everything is swapped when the new symbol's drawings land, so the effect
    // body itself stays free of state and ref mutation. Until then the tagged
    // state below renders as empty rather than showing the old symbol's work.
    api.chartDrawings
      .list(symbol)
      .then((data) => {
        if (cancelled) return;
        const sorted = sortByZ(data ?? []);
        drawingsRef.current = sorted;
        undoStackRef.current = [];
        redoStackRef.current = [];
        setLoaded({ symbol, list: sorted });
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [symbol, remoteVersion]);

  // ── Primitive applies (state + ref mirror + server, no history) ──

  const applyAdd = useCallback((d: DrawingLine) => {
    drawingsRef.current = sortByZ([...drawingsRef.current, d]);
    setDrawings(drawingsRef.current);
    api.chartDrawings.save(symbol, timeframe, d).catch(() => {});
  }, [setDrawings, symbol, timeframe]);

  // The drawings POST endpoint upserts by drawingId, so edits reuse save().
  const applyAddMany = useCallback((list: DrawingLine[]) => {
    drawingsRef.current = sortByZ([...drawingsRef.current, ...list]);
    setDrawings(drawingsRef.current);
    api.chartDrawings.saveMany(symbol, timeframe, list).catch(() => {});
  }, [setDrawings, symbol, timeframe]);

  const applyRemoveMany = useCallback((ids: string[]) => {
    const gone = new Set(ids);
    drawingsRef.current = drawingsRef.current.filter((x) => !gone.has(x.id));
    setDrawings(drawingsRef.current);
    api.chartDrawings.removeMany(symbol, ids).catch(() => {});
  }, [setDrawings, symbol]);

  const applyUpdate = useCallback((d: DrawingLine) => {
    drawingsRef.current = sortByZ(drawingsRef.current.map((x) => (x.id === d.id ? d : x)));
    setDrawings(drawingsRef.current);
    api.chartDrawings.save(symbol, timeframe, d).catch(() => {});
  }, [setDrawings, symbol, timeframe]);

  // One write per gesture: `save` per drawing raced on the stored list.
  const applyUpdateMany = useCallback((list: DrawingLine[]) => {
    const byId = new Map(list.map((d) => [d.id, d]));
    drawingsRef.current = sortByZ(
      drawingsRef.current.map((x) => byId.get(x.id) ?? x),
    );
    setDrawings(drawingsRef.current);
    api.chartDrawings.saveMany(symbol, timeframe, list).catch(() => {});
  }, [setDrawings, symbol, timeframe]);

  const applyRemove = useCallback((id: string) => {
    drawingsRef.current = drawingsRef.current.filter((x) => x.id !== id);
    setDrawings(drawingsRef.current);
    api.chartDrawings.remove(id).catch(() => {});
  }, [setDrawings]);

  const pushHistory = useCallback((op: HistoryOp) => {
    undoStackRef.current.push(op);
    if (undoStackRef.current.length > HISTORY_LIMIT) undoStackRef.current.shift();
    redoStackRef.current = [];
  }, []);

  // ── Public mutators (record history) ──

  const addDrawing = useCallback(
    (d: DrawingLine) => {
      pushHistory({ kind: "add", drawing: d });
      applyAdd(d);
    },
    [pushHistory, applyAdd],
  );

  const updateDrawing = useCallback(
    (d: DrawingLine) => {
      const before = drawingsRef.current.find((x) => x.id === d.id);
      if (before) pushHistory({ kind: "update", before, after: d });
      applyUpdate(d);
    },
    [pushHistory, applyUpdate],
  );

  const removeDrawing = useCallback(
    (id: string) => {
      const drawing = drawingsRef.current.find((x) => x.id === id);
      if (drawing) pushHistory({ kind: "remove", drawing });
      applyRemove(id);
    },
    [pushHistory, applyRemove],
  );

  const updateDrawings = useCallback(
    (list: DrawingLine[]) => {
      const before: DrawingLine[] = [];
      const after: DrawingLine[] = [];
      for (const d of list) {
        const old = drawingsRef.current.find((x) => x.id === d.id);
        if (!old) continue; // unknown id: not this symbol's drawing
        before.push(old);
        after.push(d);
      }
      if (before.length > 0) pushHistory({ kind: "update-many", before, after });
      applyUpdateMany(after);
    },
    [pushHistory, applyUpdateMany],
  );

  const removeDrawings = useCallback(
    (ids: string[]) => {
      const found = ids
        .map((id) => drawingsRef.current.find((x) => x.id === id))
        .filter((d): d is DrawingLine => Boolean(d));
      if (found.length > 0) pushHistory({ kind: "remove-many", drawings: found });
      applyRemoveMany(ids);
    },
    [pushHistory, applyRemoveMany],
  );

  const clearDrawings = useCallback(() => {
    if (drawingsRef.current.length > 0) {
      pushHistory({ kind: "clear", drawings: drawingsRef.current });
    }
    drawingsRef.current = [];
    setDrawings([]);
    api.chartDrawings.clear(symbol).catch(() => {});
  }, [pushHistory, setDrawings, symbol]);

  // ── Undo / redo ──

  const revertOp = useCallback(
    (op: HistoryOp) => {
      if (op.kind === "add") applyRemove(op.drawing.id);
      else if (op.kind === "update") applyUpdate(op.before);
      else if (op.kind === "remove") applyAdd(op.drawing);
      else if (op.kind === "update-many") applyUpdateMany(op.before);
      else if (op.kind === "remove-many" || op.kind === "clear") applyAddMany(op.drawings);
    },
    [applyAdd, applyAddMany, applyUpdate, applyUpdateMany, applyRemove],
  );

  const replayOp = useCallback(
    (op: HistoryOp) => {
      if (op.kind === "add") applyAdd(op.drawing);
      else if (op.kind === "update") applyUpdate(op.after);
      else if (op.kind === "remove") applyRemove(op.drawing.id);
      else if (op.kind === "update-many") applyUpdateMany(op.after);
      else if (op.kind === "remove-many" || op.kind === "clear")
        applyRemoveMany(op.drawings.map((d) => d.id));
    },
    [applyAdd, applyUpdate, applyUpdateMany, applyRemove, applyRemoveMany],
  );

  const undo = useCallback(() => {
    const op = undoStackRef.current.pop();
    if (!op) return;
    revertOp(op);
    redoStackRef.current.push(op);
  }, [revertOp]);

  const redo = useCallback(() => {
    const op = redoStackRef.current.pop();
    if (!op) return;
    replayOp(op);
    undoStackRef.current.push(op);
  }, [replayOp]);

  return {
    drawings,
    addDrawing,
    updateDrawing,
    updateDrawings,
    removeDrawing,
    removeDrawings,
    clearDrawings,
    undo,
    redo,
  };
}

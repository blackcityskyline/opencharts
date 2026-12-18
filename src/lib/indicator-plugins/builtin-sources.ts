import type { IndicatorPlugin } from "./types.ts";

/**
 * SDK script source for each built-in indicator.
 *
 * Editing a built-in's source turns it into an ordinary SDK script: the editor
 * starts from this source, the sandbox runs it, and the saved version lives in
 * `oc_scripts`. The native `compute` stays for unedited indicators.
 */

function inputsOf(plugin: IndicatorPlugin): string {
  if (plugin.params.length === 0) return "";
  const rows = plugin.params.map((param) => {
    const float =
      !Number.isInteger(param.default) || (param.step !== undefined && param.step < 1);
    const opts: string[] = [];
    if (param.min !== undefined) opts.push(`min: ${param.min}`);
    if (param.max !== undefined) opts.push(`max: ${param.max}`);
    if (param.step !== undefined) opts.push(`step: ${param.step}`);
    opts.push(`label: ${JSON.stringify(param.label)}`);
    return `    ${param.key}: input.${float ? "float" : "int"}(${param.default}, { ${opts.join(", ")} })`;
  });
  return `  inputs: {\n${rows.join(",\n")}\n  },\n`;
}

function wrap(plugin: IndicatorPlugin, plots: string, setup: string, bar: string): string {
  return `indicator({
  id: ${JSON.stringify(plugin.id)},
  name: ${JSON.stringify(plugin.label)},
  overlay: ${plugin.pane === "overlay"},
${inputsOf(plugin)}  plots: {
${plots}
  },
  setup(c) {
${setup}
  },
  bar(c, s) {
${bar}
  },
});
`;
}

/** The editable SDK source of a built-in plugin. */
export function builtinSeedSource(plugin: IndicatorPlugin): string {
  switch (plugin.id) {
    case "SMA":
      return wrap(
        plugin,
        '    sma: { title: "SMA", kind: "line", color: "#f0b90b" }',
        "    return { sma: c.ta.sma(c.close, c.inputs.period) };",
        '    c.plot("sma", s.sma.at(0));',
      );
    case "EMA":
      return wrap(
        plugin,
        '    ema: { title: "EMA", kind: "line", color: "#e377c2" }',
        "    return { ema: c.ta.ema(c.close, c.inputs.period) };",
        '    c.plot("ema", s.ema.at(0));',
      );
    case "RSI":
      return wrap(
        plugin,
        '    rsi: { title: "RSI", kind: "line", color: "#8884d8" }',
        "    return { rsi: c.ta.rsi(c.close, c.inputs.period) };",
        `    c.plot("rsi", s.rsi.at(0));
    c.hline(70, { color: "#555", lineStyle: "dashed" });
    c.hline(30, { color: "#555", lineStyle: "dashed" });`,
      );
    case "MACD":
      return wrap(
        plugin,
        `    macd: { kind: "line", color: "#2196f3" },
    signal: { kind: "line", color: "#ff9800" },
    histogram: { kind: "histogram", color: "#26a69a" }`,
        `    const fast = c.ta.ema(c.close, c.inputs.fast);
    const slow = c.ta.ema(c.close, c.inputs.slow);
    const line = c.derive(() => fast.at(0) - slow.at(0));
    const signal = c.ta.ema(line, c.inputs.signal);
    const histogram = c.derive(() => line.at(0) - signal.at(0));
    return { line, signal, histogram };`,
        `    c.plot("macd", s.line.at(0));
    c.plot("signal", s.signal.at(0));
    const v = s.histogram.at(0);
    c.plot("histogram", v, { color: v >= 0 ? "#26a69a99" : "#ef535099" });`,
      );
    case "BOLL":
      return wrap(
        plugin,
        `    upper: { kind: "line", color: "#26a69a80" },
    middle: { kind: "line", color: "#26a69a" },
    lower: { kind: "line", color: "#26a69a80" }`,
        `    const middle = c.ta.sma(c.close, c.inputs.period);
    const deviation = c.ta.stdev(c.close, c.inputs.period);
    return { middle, deviation };`,
        `    const middle = s.middle.at(0);
    const offset = s.deviation.at(0) * c.inputs.stdDev;
    c.plot("middle", middle);
    c.plot("upper", middle + offset);
    c.plot("lower", middle - offset);`,
      );
    case "ATR":
      return wrap(
        plugin,
        '    atr: { kind: "line", color: "#ff7043" }',
        "    return { atr: c.ta.atr(c.high, c.low, c.close, c.inputs.period) };",
        '    c.plot("atr", s.atr.at(0));',
      );
    case "STOCH":
      return wrap(
        plugin,
        `    k: { kind: "line", color: "#ab47bc" },
    d: { kind: "line", color: "#ff7043" }`,
        `    const highest = c.ta.highest(c.high, c.inputs.kPeriod);
    const lowest = c.ta.lowest(c.low, c.inputs.kPeriod);
    const k = c.derive((cc) => {
      const high = highest.at(0);
      const low = lowest.at(0);
      if (!Number.isFinite(high) || !Number.isFinite(low)) return Number.NaN;
      const range = high - low;
      return range === 0 ? 50 : ((cc.close.at(0) - low) / range) * 100;
    });
    const d = c.ta.sma(k, c.inputs.dPeriod);
    return { k, d };`,
        `    c.plot("k", s.k.at(0));
    c.plot("d", s.d.at(0));`,
      );
    case "VWAP":
      return wrap(
        plugin,
        '    vwap: { kind: "line", color: "#42a5f5", width: 2, lineStyle: "dashed" }',
        `    return { priceVolume: c.var(0), volume: c.var(0) };`,
        `    const typical = (c.high.at(0) + c.low.at(0) + c.close.at(0)) / 3;
    const volume = Number.isFinite(c.volume.at(0)) && c.volume.at(0) > 0 ? c.volume.at(0) : 0;
    s.priceVolume.value += typical * volume;
    s.volume.value += volume;
    c.plot("vwap", s.volume.value > 0 ? s.priceVolume.value / s.volume.value : typical);`,
      );
    case "VOL":
      return wrap(
        plugin,
        `    up: { kind: "histogram", color: "#26a69a99" },
    down: { kind: "histogram", color: "#ef535099" },
    ma: { kind: "line", color: "#f0b90b" }`,
        "    return { volumes: c.var([]) };",
        `    const volume = c.volume.at(0);
    const volumes = Number.isFinite(volume) && volume > 0 ? [...s.volumes.value, volume] : s.volumes.value;
    if (Number.isFinite(volume) && volume > 0) {
      c.plot(c.close.at(0) >= c.open.at(0) ? "up" : "down", volume);
      s.volumes.value = volumes;
    }
    const period = c.inputs.ma;
    if (period > 0 && volumes.length >= period) {
      let sum = 0;
      for (let i = volumes.length - period; i < volumes.length; i++) sum += volumes[i];
      c.plot("ma", sum / period);
    }`,
      );
    case "TT_EMA":
      return wrap(
        plugin,
        `    ema1: { kind: "line", color: "#48464664" },
    ema2: { kind: "line", color: "#2195f323" },
    ema3: { kind: "line", color: "#48ac4b1a" }`,
        `    return {
      ema1: c.ta.ema(c.ohlc4, c.inputs.length1),
      ema2: c.ta.ema(c.ohlc4, c.inputs.length2),
      ema3: c.ta.ema(c.ohlc4, c.inputs.length3),
    };`,
        `    if (c.inputs.show1) c.plot("ema1", s.ema1.at(0));
    if (c.inputs.show2) c.plot("ema2", s.ema2.at(0));
    if (c.inputs.show3) c.plot("ema3", s.ema3.at(0));`,
      );
    case "TT_KC":
      return wrap(
        plugin,
        `    upper: { kind: "line", color: "#2962ff" },
    basis: { kind: "line", color: "#2962ff" },
    lower: { kind: "line", color: "#2962ff" }`,
        `    const length = c.inputs.length;
    const basis = c.inputs.maType === 0 ? c.ta.ema(c.close, length) : c.ta.sma(c.close, length);
    let range;
    if (c.inputs.bandStyle === 1) {
      range = c.ta.tr(c.high, c.low, c.close);
    } else if (c.inputs.bandStyle === 2) {
      const gap = c.derive((cc) => cc.high.at(0) - cc.low.at(0));
      range = c.ta.rma(gap, length);
    } else {
      range = c.ta.atr(c.high, c.low, c.close, c.inputs.atrLength);
    }
    return { basis, range };`,
        `    const basis = s.basis.at(0);
    const range = s.range.at(0);
    if (!Number.isFinite(basis) || !Number.isFinite(range)) return;
    const mult = c.inputs.mult;
    c.plot("upper", basis + range * mult);
    c.plot("basis", basis);
    c.plot("lower", basis - range * mult);`,
      );
    case "TT_FRACTALS":
      return wrap(
        plugin,
        "",
        `    const promoted = (entries) => {
      if (entries.length < 3) return null;
      const last = entries[entries.length - 1];
      const mid = entries[entries.length - 2];
      const third = entries[entries.length - 3];
      const extreme = mid.isHigh
        ? last.price < mid.price && mid.price > third.price
        : last.price > mid.price && mid.price < third.price;
      return extreme ? mid : null;
    };
    const add = (st, it, lt, pivot) => {
      const nextSt = [...st, pivot];
      const added = [{ tier: "st", pivot }];
      const up = promoted(nextSt);
      if (!up) return { st: nextSt, it, lt, added };
      if (it.length > 0 && it[it.length - 1].price === up.price) {
        return { st: nextSt, it, lt, added };
      }
      const nextIt = [...it, up];
      added.push({ tier: "it", pivot: up });
      const up2 = promoted(nextIt);
      if (!up2 || (lt.length > 0 && lt[lt.length - 1].price === up2.price)) {
        return { st: nextSt, it: nextIt, lt, added };
      }
      added.push({ tier: "lt", pivot: up2 });
      return { st: nextSt, it: nextIt, lt: [...lt, up2], added };
    };
    return {
      add,
      times: c.var([]),
      stHigh: c.var([]), stLow: c.var([]),
      itHigh: c.var([]), itLow: c.var([]),
      ltHigh: c.var([]), ltLow: c.var([]),
    };`,
        `    const dp = Math.max(2, Math.floor(c.inputs.periods));
    const span = c.inputs.bars === 5 ? dp : dp - 1;
    const times = [...s.times.value, c.time];
    while (times.length > span + 1) times.shift();
    s.times.value = times;
    if (c.i < 2 * span) return;
    const pivotTime = times[times.length - 1 - span];
    const centerHigh = c.high.at(span);
    const centerLow = c.low.at(span);
    let isHigh = true;
    let isLow = true;
    for (let k = 1; k <= span; k++) {
      const leftHigh = c.high.at(span + k);
      const rightHigh = c.high.at(span - k);
      if (!Number.isFinite(leftHigh) || !Number.isFinite(rightHigh)) return;
      if (leftHigh >= centerHigh || rightHigh >= centerHigh) isHigh = false;
      if (c.low.at(span + k) <= centerLow || c.low.at(span - k) <= centerLow) isLow = false;
      if (!isHigh && !isLow) break;
    }
    const emit = (added) => {
      for (const item of added) {
        const pivot = item.pivot;
        let color = null;
        let size = 1;
        if (item.tier === "st" && c.inputs.showShortTerm) color = "#000000";
        if (item.tier === "it" && c.inputs.showIntermediate) { color = "#ffa500"; size = 1.2; }
        if (item.tier === "lt" && c.inputs.showLongTerm) { color = "#008000"; size = 1.5; }
        if (!color) continue;
        c.mark({
          time: pivot.time,
          position: pivot.isHigh ? "aboveBar" : "belowBar",
          shape: pivot.isHigh ? "arrowDown" : "arrowUp",
          color,
          size,
        });
      }
    };
    if (isHigh) {
      const result = s.add(s.stHigh.value, s.itHigh.value, s.ltHigh.value, {
        time: pivotTime, price: centerHigh, isHigh: true,
      });
      s.stHigh.value = result.st;
      s.itHigh.value = result.it;
      s.ltHigh.value = result.lt;
      emit(result.added);
    }
    if (isLow) {
      const result = s.add(s.stLow.value, s.itLow.value, s.ltLow.value, {
        time: pivotTime, price: centerLow, isHigh: false,
      });
      s.stLow.value = result.st;
      s.itLow.value = result.it;
      s.ltLow.value = result.lt;
      emit(result.added);
    }`,
      );
    case "TT_310":
      return wrap(
        plugin,
        `    histogram: { kind: "histogram", color: "#2e7d32" },
    line: { kind: "line", color: "#008000" },
    signal: { kind: "line", color: "#c62828" }`,
        `    const fast = c.ta.sma(c.close, c.inputs.fast);
    const slow = c.ta.sma(c.close, c.inputs.slow);
    const line = c.derive(() => fast.at(0) - slow.at(0));
    const signal = c.ta.sma(line, c.inputs.signal);
    return { line, signal };`,
        `    const value = s.line.at(0);
    if (!Number.isFinite(value)) return;
    c.plot("histogram", value, { color: value >= 0 ? "#2e7d3280" : "#c6282880" });
    c.plot("line", value);
    c.plot("signal", s.signal.at(0));
    c.hline(0, { color: "#888", lineStyle: "solid" });`,
      );
    case "TT_RSI_DIV":
      return wrap(
        plugin,
        `    rsi: { kind: "line", color: "#7e57c2" },
    smoothing: { kind: "line", color: "#d4c200" }`,
        `    const rsi = c.ta.rsi(c.close, c.inputs.period);
    const smoothing = c.inputs.maType === 0
      ? null
      : c.inputs.maType === 2
        ? c.ta.ema(rsi, c.inputs.maLength)
        : c.ta.sma(rsi, c.inputs.maLength);
    return {
      rsi,
      smoothing,
      history: c.var([]),
      lastLow: c.var(null),
      lastHigh: c.var(null),
    };`,
        `    const value = s.rsi.at(0);
    const history = [...s.history.value, {
      time: c.time,
      rsi: Number.isFinite(value) ? value : null,
      low: c.low.at(0),
      high: c.high.at(0),
    }];
    while (history.length > 200) history.shift();
    s.history.value = history;
    c.plot("rsi", value);
    if (s.smoothing) c.plot("smoothing", s.smoothing.at(0));
    c.hline(70, { color: "#787b86", lineStyle: "dashed" });
    c.hline(50, { color: "#787b8650", lineStyle: "dashed" });
    c.hline(30, { color: "#787b86", lineStyle: "dashed" });
    if (!c.inputs.showRegular && !c.inputs.showHidden) return;
    const lb = 5;
    const at = history.length - 1;
    const center = at - lb;
    if (center - lb < 0) return;
    const isPivot = (kind) => {
      const v = history[center].rsi;
      if (v == null) return false;
      for (let k = 1; k <= lb; k++) {
        const left = history[center - k].rsi;
        const right = history[center + k].rsi;
        if (left == null || right == null) return false;
        if (kind === "low" ? left <= v || right <= v : left >= v || right >= v) return false;
      }
      return true;
    };
    const inRange = (previous, current) => {
      if (!previous) return false;
      const bars = current.at - previous.at;
      return bars >= 5 && bars <= 60;
    };
    if (isPivot("low")) {
      const current = {
        index: center,
        time: history[center].time,
        rsi: history[center].rsi,
        price: history[center].low,
        at: c.i,
      };
      const previous = s.lastLow.value;
      s.lastLow.value = current;
      if (inRange(previous, current)) {
        const priceLL = current.price < previous.price;
        const priceHL = current.price > previous.price;
        const oscHL = current.rsi > previous.rsi;
        const oscLL = current.rsi < previous.rsi;
        if (c.inputs.showRegular && priceLL && oscHL) {
          c.mark({ time: current.time, position: "belowBar", shape: "arrowUp", color: "#4caf50", text: "Bull" });
        }
        if (c.inputs.showHidden && priceHL && oscLL) {
          c.mark({ time: current.time, position: "belowBar", shape: "arrowUp", color: "#4caf5080", text: "H Bull" });
        }
      }
    }
    if (isPivot("high")) {
      const current = {
        index: center,
        time: history[center].time,
        rsi: history[center].rsi,
        price: history[center].high,
        at: c.i,
      };
      const previous = s.lastHigh.value;
      s.lastHigh.value = current;
      if (inRange(previous, current)) {
        const priceHH = current.price > previous.price;
        const priceLH = current.price < previous.price;
        const oscLH = current.rsi < previous.rsi;
        const oscHH = current.rsi > previous.rsi;
        if (c.inputs.showRegular && priceHH && oscLH) {
          c.mark({ time: current.time, position: "aboveBar", shape: "arrowDown", color: "#f44336", text: "Bear" });
        }
        if (c.inputs.showHidden && priceLH && oscHH) {
          c.mark({ time: current.time, position: "aboveBar", shape: "arrowDown", color: "#f4433680", text: "H Bear" });
        }
      }
    }`,
      );
    case "SDK_SCRIPT":
      return wrap(
        plugin,
        '    sma: { kind: "line", color: "#8b5cf6" }',
        "    return { sma: c.ta.sma(c.close, 20) };",
        '    c.plot("sma", s.sma.at(0));',
      );
    default:
      return wrap(
        plugin,
        '    line: { kind: "line" }',
        "    return { line: c.ta.sma(c.close, 20) };",
        '    c.plot("line", s.line.at(0));',
      );
  }
}

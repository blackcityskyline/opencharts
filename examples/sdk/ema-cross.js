// EMA cross — the reference script from docs/INDICATOR_SDK.md.
indicator({
  id: "example.ema-cross",
  name: "EMA cross",
  version: "1.0.0",
  overlay: true,
  inputs: {
    fast: input.int(9, { min: 1, label: "Fast" }),
    slow: input.int(21, { min: 2, label: "Slow" }),
    up: input.color("#0ecb81"),
    down: input.color("#f6465d"),
  },
  plots: {
    fast: { title: "Fast EMA", kind: "line", color: "#f0b90b", width: 1 },
    slow: { title: "Slow EMA", kind: "line", color: "#2962ff", width: 2 },
  },
  alerts: { cross: { title: "EMA cross" } },

  setup(c) {
    const fast = c.ta.ema(c.close, c.inputs.fast);
    const slow = c.ta.ema(c.close, c.inputs.slow);
    return {
      fast,
      slow,
      up: c.ta.crossover(fast, slow),
      down: c.ta.crossunder(fast, slow),
    };
  },
  bar(c, s) {
    c.plot("fast", s.fast.at(0));
    c.plot("slow", s.slow.at(0));
    if (s.up.at(0) === 1) {
      c.mark({ shape: "arrowUp", position: "belowBar", color: c.inputs.up });
      c.alert("cross", "Fast EMA crossed above slow EMA");
    }
    if (s.down.at(0) === 1) {
      c.mark({ shape: "arrowDown", position: "aboveBar", color: c.inputs.down });
      c.alert("cross", "Fast EMA crossed below slow EMA");
    }
  },
});

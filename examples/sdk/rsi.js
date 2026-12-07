// Wilder RSI with overbought/oversold levels.
indicator({
  id: "example.rsi",
  name: "RSI",
  version: "1.0.0",
  overlay: false,
  inputs: {
    length: input.int(14, { min: 2, max: 200, label: "Length" }),
  },
  plots: {
    rsi: { title: "RSI", kind: "line", color: "#7e57c2" },
  },
  setup(c) {
    return { rsi: c.ta.rsi(c.close, c.inputs.length) };
  },
  bar(c, s) {
    c.plot("rsi", s.rsi.at(0));
    c.hline(70, { title: "Overbought", color: "#f6465d", lineStyle: "dashed" });
    c.hline(30, { title: "Oversold", color: "#0ecb81", lineStyle: "dashed" });
  },
});

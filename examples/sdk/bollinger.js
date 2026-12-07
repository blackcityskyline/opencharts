// Bollinger Bands: SMA middle, population standard deviation around it.
indicator({
  id: "example.bollinger",
  name: "Bollinger Bands",
  version: "1.0.0",
  overlay: true,
  inputs: {
    length: input.int(20, { min: 2, max: 500, label: "Length" }),
    mult: input.float(2, { min: 0.1, max: 10, step: 0.1, label: "Std devs" }),
  },
  plots: {
    upper: { title: "Upper", kind: "line", color: "#26a69a" },
    middle: { title: "Middle", kind: "line", color: "#f0b90b" },
    lower: { title: "Lower", kind: "line", color: "#26a69a" },
  },
  setup(c) {
    return {
      middle: c.ta.sma(c.close, c.inputs.length),
      deviation: c.ta.stdev(c.close, c.inputs.length),
    };
  },
  bar(c, s) {
    const middle = s.middle.at(0);
    const offset = s.deviation.at(0) * c.inputs.mult;
    c.plot("middle", middle);
    c.plot("upper", middle + offset);
    c.plot("lower", middle - offset);
  },
});

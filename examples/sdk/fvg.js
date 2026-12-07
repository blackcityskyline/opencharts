// Fair value gaps: a bullish gap is high[i-2] < low[i], a bearish one
// high[i] < low[i-2]. The zone extends right until price trades back through it.
indicator({
  id: "example.fvg",
  name: "Fair value gaps",
  version: "1.0.0",
  overlay: true,
  inputs: {
    showFilled: input.bool(false, { label: "Keep filled gaps" }),
    minSize: input.float(0, { min: 0, label: "Min gap size" }),
  },
  setup() {
    return { gaps: [], times: [] };
  },
  bar(c, s) {
    s.times.push(c.time);
    if (s.times.length > 3) s.times.shift();

    for (const gap of s.gaps) {
      if (gap.filled) continue;
      const filled = gap.dir > 0 ? c.low.at(0) <= gap.bottom : c.high.at(0) >= gap.top;
      if (!filled) continue;
      gap.filled = true;
      if (c.inputs.showFilled) gap.box.set({ extendRight: false, time2: c.time });
      else gap.box.remove();
    }

    if (s.times.length < 3) return;
    const bull = c.low.at(0) > c.high.at(2);
    const bear = c.high.at(0) < c.low.at(2);
    if (!bull && !bear) return;

    const top = bull ? c.low.at(0) : c.low.at(2);
    const bottom = bull ? c.high.at(2) : c.high.at(0);
    if (top - bottom < c.inputs.minSize) return;

    const box = c.draw.box({
      time1: s.times[0],
      price1: bottom,
      time2: c.time,
      price2: top,
      color: bull ? "#0ecb8122" : "#f6465d22",
      borderColor: bull ? "#0ecb81" : "#f6465d",
      extendRight: true,
      text: "FVG",
    });
    s.gaps.push({ box, top, bottom, dir: bull ? 1 : -1, filled: false });
  },
});

// Williams fractals: a high that is the highest of five bars, confirmed two
// bars later (that is when the marker can be drawn).
indicator({
  id: "example.fractals",
  name: "Williams fractals",
  version: "1.0.0",
  overlay: true,
  setup() {
    return { highs: [], lows: [], times: [] };
  },
  bar(c, s) {
    s.highs.push(c.high.at(0));
    s.lows.push(c.low.at(0));
    s.times.push(c.time);
    if (s.times.length > 5) {
      s.highs.shift();
      s.lows.shift();
      s.times.shift();
    }
    if (s.times.length < 5) return;

    const [h0, h1, h2, h3, h4] = s.highs;
    const [l0, l1, l2, l3, l4] = s.lows;
    if (h2 > h0 && h2 > h1 && h2 > h3 && h2 > h4) {
      c.mark({ shape: "arrowDown", position: "aboveBar", color: "#f6465d", text: "HH" });
    }
    if (l2 < l0 && l2 < l1 && l2 < l3 && l2 < l4) {
      c.mark({ shape: "arrowUp", position: "belowBar", color: "#0ecb81", text: "LL" });
    }
  },
});

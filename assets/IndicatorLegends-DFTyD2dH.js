const __vite__mapDeps=(i,m=__vite__mapDeps,d=(m.f||(m.f=["assets/ScriptEditor-Cv9H2YuE.js","assets/vendor-react-BS8e7wcA.js","assets/index-DE8cS_G9.js","assets/vendor-icons-zNggbH0e.js","assets/index-vx9EM-cJ.css"])))=>i.map(i=>d[i]);
import{z as fe,A as de,E as Ne,F as Se,G as Ce,I as Le,J as q,K as He,L as Te,M as Ee,c as re,S as ve,N as $e,P as Ie,Q as _,R as Q,U as Ae,V as Me,W as Ve,X as De,Y as _e,Z,$ as U,a0 as pe,_ as Oe,a1 as Be,a2 as Pe,a3 as Fe}from"./index-DE8cS_G9.js";import{r as u,j as e}from"./vendor-react-BS8e7wcA.js";import{g as ge,r as ze,ac as ee,ad as te,ae as me,af as Re,o as se,ag as Ke,X as Je,n as Ye,q as he,O as Ge,ah as Xe,ai as qe,aj as We,ak as Qe,j as Ze}from"./vendor-icons-zNggbH0e.js";function Ue(s){return s.params.length===0?"":`  inputs: {
${s.params.map(l=>{const b=!Number.isInteger(l.default)||l.step!==void 0&&l.step<1,o=[];return l.min!==void 0&&o.push(`min: ${l.min}`),l.max!==void 0&&o.push(`max: ${l.max}`),l.step!==void 0&&o.push(`step: ${l.step}`),o.push(`label: ${JSON.stringify(l.label)}`),`    ${l.key}: input.${b?"float":"int"}(${l.default}, { ${o.join(", ")} })`}).join(`,
`)}
  },
`}function y(s,n,l,b){return`indicator({
  id: ${JSON.stringify(s.id)},
  name: ${JSON.stringify(s.label)},
  overlay: ${s.pane==="overlay"},
${Ue(s)}  plots: {
${n}
  },
  setup(c) {
${l}
  },
  bar(c, s) {
${b}
  },
});
`}function xe(s){switch(s.id){case"SMA":return y(s,'    sma: { title: "SMA", kind: "line", color: "#f0b90b" }',"    return { sma: c.ta.sma(c.close, c.inputs.period) };",'    c.plot("sma", s.sma.at(0));');case"EMA":return y(s,'    ema: { title: "EMA", kind: "line", color: "#e377c2" }',"    return { ema: c.ta.ema(c.close, c.inputs.period) };",'    c.plot("ema", s.ema.at(0));');case"RSI":return y(s,'    rsi: { title: "RSI", kind: "line", color: "#8884d8" }',"    return { rsi: c.ta.rsi(c.close, c.inputs.period) };",`    c.plot("rsi", s.rsi.at(0));
    c.hline(70, { color: "#555", lineStyle: "dashed" });
    c.hline(30, { color: "#555", lineStyle: "dashed" });`);case"MACD":return y(s,`    macd: { kind: "line", color: "#2196f3" },
    signal: { kind: "line", color: "#ff9800" },
    histogram: { kind: "histogram", color: "#26a69a" }`,`    const fast = c.ta.ema(c.close, c.inputs.fast);
    const slow = c.ta.ema(c.close, c.inputs.slow);
    const line = c.derive(() => fast.at(0) - slow.at(0));
    const signal = c.ta.ema(line, c.inputs.signal);
    const histogram = c.derive(() => line.at(0) - signal.at(0));
    return { line, signal, histogram };`,`    c.plot("macd", s.line.at(0));
    c.plot("signal", s.signal.at(0));
    const v = s.histogram.at(0);
    c.plot("histogram", v, { color: v >= 0 ? "#26a69a99" : "#ef535099" });`);case"BOLL":return y(s,`    upper: { kind: "line", color: "#26a69a80" },
    middle: { kind: "line", color: "#26a69a" },
    lower: { kind: "line", color: "#26a69a80" }`,`    const middle = c.ta.sma(c.close, c.inputs.period);
    const deviation = c.ta.stdev(c.close, c.inputs.period);
    return { middle, deviation };`,`    const middle = s.middle.at(0);
    const offset = s.deviation.at(0) * c.inputs.stdDev;
    c.plot("middle", middle);
    c.plot("upper", middle + offset);
    c.plot("lower", middle - offset);`);case"ATR":return y(s,'    atr: { kind: "line", color: "#ff7043" }',"    return { atr: c.ta.atr(c.high, c.low, c.close, c.inputs.period) };",'    c.plot("atr", s.atr.at(0));');case"STOCH":return y(s,`    k: { kind: "line", color: "#ab47bc" },
    d: { kind: "line", color: "#ff7043" }`,`    const highest = c.ta.highest(c.high, c.inputs.kPeriod);
    const lowest = c.ta.lowest(c.low, c.inputs.kPeriod);
    const k = c.derive((cc) => {
      const high = highest.at(0);
      const low = lowest.at(0);
      if (!Number.isFinite(high) || !Number.isFinite(low)) return Number.NaN;
      const range = high - low;
      return range === 0 ? 50 : ((cc.close.at(0) - low) / range) * 100;
    });
    const d = c.ta.sma(k, c.inputs.dPeriod);
    return { k, d };`,`    c.plot("k", s.k.at(0));
    c.plot("d", s.d.at(0));`);case"VWAP":return y(s,'    vwap: { kind: "line", color: "#42a5f5", width: 2, lineStyle: "dashed" }',"    return { priceVolume: c.var(0), volume: c.var(0) };",`    const typical = (c.high.at(0) + c.low.at(0) + c.close.at(0)) / 3;
    const volume = Number.isFinite(c.volume.at(0)) && c.volume.at(0) > 0 ? c.volume.at(0) : 0;
    s.priceVolume.value += typical * volume;
    s.volume.value += volume;
    c.plot("vwap", s.volume.value > 0 ? s.priceVolume.value / s.volume.value : typical);`);case"VOL":return y(s,`    up: { kind: "histogram", color: "#26a69a99" },
    down: { kind: "histogram", color: "#ef535099" },
    ma: { kind: "line", color: "#f0b90b" }`,"    return { volumes: c.var([]) };",`    const volume = c.volume.at(0);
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
    }`);case"TT_EMA":return y(s,`    ema1: { kind: "line", color: "#48464664" },
    ema2: { kind: "line", color: "#2195f323" },
    ema3: { kind: "line", color: "#48ac4b1a" }`,`    return {
      ema1: c.ta.ema(c.ohlc4, c.inputs.length1),
      ema2: c.ta.ema(c.ohlc4, c.inputs.length2),
      ema3: c.ta.ema(c.ohlc4, c.inputs.length3),
    };`,`    if (c.inputs.show1) c.plot("ema1", s.ema1.at(0));
    if (c.inputs.show2) c.plot("ema2", s.ema2.at(0));
    if (c.inputs.show3) c.plot("ema3", s.ema3.at(0));`);case"TT_KC":return y(s,`    upper: { kind: "line", color: "#2962ff" },
    basis: { kind: "line", color: "#2962ff" },
    lower: { kind: "line", color: "#2962ff" }`,`    const length = c.inputs.length;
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
    return { basis, range };`,`    const basis = s.basis.at(0);
    const range = s.range.at(0);
    if (!Number.isFinite(basis) || !Number.isFinite(range)) return;
    const mult = c.inputs.mult;
    c.plot("upper", basis + range * mult);
    c.plot("basis", basis);
    c.plot("lower", basis - range * mult);`);case"TT_FRACTALS":return y(s,"",`    const promoted = (entries) => {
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
    };`,`    const dp = Math.max(2, Math.floor(c.inputs.periods));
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
    }`);case"TT_310":return y(s,`    histogram: { kind: "histogram", color: "#2e7d32" },
    line: { kind: "line", color: "#008000" },
    signal: { kind: "line", color: "#c62828" }`,`    const fast = c.ta.sma(c.close, c.inputs.fast);
    const slow = c.ta.sma(c.close, c.inputs.slow);
    const line = c.derive(() => fast.at(0) - slow.at(0));
    const signal = c.ta.sma(line, c.inputs.signal);
    return { line, signal };`,`    const value = s.line.at(0);
    if (!Number.isFinite(value)) return;
    c.plot("histogram", value, { color: value >= 0 ? "#2e7d3280" : "#c6282880" });
    c.plot("line", value);
    c.plot("signal", s.signal.at(0));
    c.hline(0, { color: "#888", lineStyle: "solid" });`);case"TT_RSI_DIV":return y(s,`    rsi: { kind: "line", color: "#7e57c2" },
    smoothing: { kind: "line", color: "#d4c200" }`,`    const rsi = c.ta.rsi(c.close, c.inputs.period);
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
    };`,`    const value = s.rsi.at(0);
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
    }`);case"SDK_SCRIPT":return y(s,'    sma: { kind: "line", color: "#8b5cf6" }',"    return { sma: c.ta.sma(c.close, 20) };",'    c.plot("sma", s.sma.at(0));');default:return y(s,'    line: { kind: "line" }',"    return { line: c.ta.sma(c.close, 20) };",'    c.plot("line", s.line.at(0));')}}const et=u.lazy(()=>Oe(()=>import("./ScriptEditor-Cv9H2YuE.js"),__vite__mapDeps([0,1,2,3,4])).then(s=>({default:s.ScriptEditor}))),we="__price",tt=[{mode:"currentAndAbove",label:"Current interval and above"},{mode:"currentAndBelow",label:"Current and below"},{mode:"currentOnly",label:"Current only"},{mode:"all",label:"All intervals"}],be={right:"right scale",newRight:"new right scale",newLeft:"new left scale",none:"no scale"};function st(s,n,l){const[b,o]=u.useState({});return u.useLayoutEffect(()=>{const h=n.current,m=l.current;if(!h||!m)return;const i=()=>{var A,L;const H=m.getBoundingClientRect(),d=(A=m.parentElement)==null?void 0:A.querySelector("[data-chart-legend-header]"),g={[we]:d?d.getBoundingClientRect().bottom-H.top+4:42},T=h.panes(),E=[];let k=0;for(let c=0;c<T.length;c++)E[c]=k,k+=((L=T[c])==null?void 0:L.getHeight())??0;for(const c of s)c.placement!=="overlay"&&(g[c.key]=(E[c.pane.paneIndex()]??0)+4);o(g)};i();const C=new ResizeObserver(i);C.observe(m);for(const H of s){const d=H.pane.getHTMLElement();d&&C.observe(d)}return window.addEventListener("resize",i),()=>{C.disconnect(),window.removeEventListener("resize",i)}},[s,n,l]),b}function j({icon:s,label:n,hint:l,onClick:b,checked:o,disabled:h}){return e.jsxs("button",{type:"button",disabled:h,title:l,onClick:b,className:re("flex w-full items-center gap-2 px-2 py-1 text-left text-[11px] hover:bg-secondary",h?"cursor-default text-muted-foreground/50":"text-foreground"),children:[e.jsx("span",{className:"flex h-3.5 w-3.5 items-center justify-center opacity-70",children:s??(o?"✓":null)}),e.jsx("span",{className:"flex-1 truncate",children:n})]})}function K({label:s,icon:n,children:l}){return e.jsxs("div",{className:"group/sub relative",children:[e.jsxs("button",{type:"button",className:"flex w-full items-center gap-2 px-2 py-1 text-left text-[11px] text-foreground hover:bg-secondary",children:[e.jsx("span",{className:"flex h-3.5 w-3.5 items-center justify-center opacity-70",children:n}),e.jsx("span",{className:"flex-1 truncate",children:s}),e.jsx(ge,{className:"h-3 w-3 opacity-60"})]}),e.jsx("div",{className:"invisible absolute left-full top-0 z-50 min-w-48 rounded border border-border bg-card py-1 shadow-xl group-focus-within/sub:visible group-hover/sub:visible",children:l})]})}function rt({instance:s,candles:n,replayCandles:l,onUpdate:b,onClose:o}){var ce,ue;const h=fe(s.type),m=s.type===ve,i=m?s.uid:h?$e(h.id):s.uid,[C,H]=u.useState(()=>{var p;const t=(p=Ie().find(w=>w.id===i))==null?void 0:p.source;return t!==void 0?t:s.source!==void 0?s.source:m?"":h?xe(h):""}),d=u.useRef(C);u.useEffect(()=>{d.current=C},[C]);const[g,T]=u.useState(""),[E,k]=u.useState(null),[A,L]=u.useState(null),[c,V]=u.useState(null),[f,D]=u.useState(!1),[N,F]=u.useState(()=>_(i)),[Y,G]=u.useState(()=>Q(i)),[O,W]=u.useState(null),[I,B]=u.useState(null);if(!h)return null;const P=t=>{const p=/\boverlay\s*:\s*(true|false)\b/.exec(t);return p?p[1]==="false"?"below":void 0:null},z=()=>{F(_(i)),G(Q(i))},r=()=>{var R;const t=((R=_(i).at(-1))==null?void 0:R.number)??0,p=d.current;Z({id:i,name:U(p,h.label),source:p,message:g.trim()||void 0});const w=_(i),M=w.at(-1);F(w),G(Q(i)),T(""),k(null),D(!0),L(M&&M.number>t?`Saved version #${M.number} as a draft. Apply it to run it on the chart.`:"No changes to save.")},x=()=>{const t=d.current;let p=_(i).at(-1);if((!p||p.source!==t)&&(Z({id:i,name:U(t,h.label),source:t,message:g.trim()||void 0}),T(""),p=_(i).at(-1)),!p)return;pe(i,p.number),z();const w=P(p.source);b(w===null?{source:p.source}:{source:p.source,pane:w}),k(null),D(!1),L(`Applied version #${p.number}.`)},v=(t,p)=>{D(!1),k(null),V(null),L("Running…"),Fe(d.current,t,s.params).then(w=>{const M=w.ok?null:w.error??{kind:"runtime",message:"failed"};k(M),V(w.logs??[]);const R=t.length;L(M?null:p?`Ran replay on ${R} bars, ${Object.keys(w.plots).length} plot(s).`:`Ran on ${R} bars, ${Object.keys(w.plots).length} plot(s).`)})},a=()=>v(n??_e(s.uid),!1),S=()=>v(l??[],!0),$=t=>t.at>0?new Date(t.at).toLocaleString():"unknown time",X=t=>{var M;const p=((M=_(i).at(-1))==null?void 0:M.number)??0,w=Be(i,t.number);d.current=t.source,H(t.source),k(null),V(null),D(!1),z(),L(w&&w.number>p?`Restored version #${t.number} as version #${w.number}. Apply it to run it.`:`Version #${t.number} is already the latest draft.`)},je=(t,p)=>{Pe(i,t,p),F(_(i))},ye=()=>{const t=m?"":xe(h);d.current=t,H(t),b({source:void 0,pane:void 0}),Z({id:i,name:U(t,h.label),source:t}),pe(i,null),z(),k(null),V(null),L(m?"Cleared the script.":"Restored the built-in source."),D(!1)},le=O!==null&&N.some(t=>t.number===O)?O:(ce=N[0])==null?void 0:ce.number,ne=I!==null&&N.some(t=>t.number===I)?I:(ue=N.at(-1))==null?void 0:ue.number,ae=N.find(t=>t.number===le),ie=N.find(t=>t.number===ne),ke=ae&&ie?Ae(ae.source,ie.source):[];return e.jsx(oe,{title:`${h.label} source`,onClose:o,full:!0,children:e.jsxs("div",{className:"flex min-h-0 flex-1 flex-col gap-2",children:[e.jsxs("div",{className:"flex flex-wrap items-center gap-2",children:[e.jsx("button",{type:"button",onClick:a,className:"rounded border border-border px-2 py-1 text-[11px]",children:"Run"}),l!==void 0&&e.jsx("button",{type:"button",onClick:S,className:"rounded border border-border px-2 py-1 text-[11px]",children:"Run replay"}),e.jsx("button",{type:"button",onClick:r,className:"rounded border border-border px-2 py-1 text-[11px]",children:"Save"}),e.jsx("button",{type:"button",onClick:x,className:"rounded bg-primary px-2 py-1 text-[11px] font-medium text-primary-foreground",children:"Apply"}),e.jsx("button",{type:"button",onClick:ye,className:"rounded border border-border px-2 py-1 text-[11px]",children:"Reset"}),e.jsx("button",{type:"button",onClick:()=>navigator.clipboard.writeText(d.current),className:"rounded border border-border px-2 py-1 text-[11px]",children:"Copy"}),e.jsx("input",{"aria-label":"Version message",value:g,onChange:t=>T(t.target.value),placeholder:"Version message",className:"w-40 rounded border border-border bg-secondary px-1.5 py-1 text-[11px] text-foreground"}),e.jsx("span",{className:"text-[11px] text-muted-foreground",children:f?"Saved.":"Tab inserts spaces, Ctrl/Cmd+S saves, Esc closes."})]}),e.jsxs("div",{className:"flex min-h-0 flex-1 gap-2",children:[e.jsxs("div",{className:"flex min-h-0 flex-1 flex-col gap-1",children:[e.jsx("div",{"data-source-editor":!0,className:"flex min-h-0 flex-1 overflow-hidden rounded border border-border bg-background",children:e.jsx(u.Suspense,{fallback:e.jsx("div",{className:"p-2 text-[11px] text-muted-foreground",children:"Loading editor…"}),children:e.jsx(et,{value:C,onChange:t=>{d.current=t,H(t),D(!1),L(null),k(null)},onSave:r,error:E})})}),e.jsxs("p",{className:"text-[11px] text-muted-foreground",children:["SDK script"," ",e.jsx("code",{children:"indicator({ ... })"}),". Runs only in the sandbox;"," ",e.jsx("code",{children:"c.ta"}),", ",e.jsx("code",{children:"c.plot"}),", ",e.jsx("code",{children:"c.mark"})," and"," ",e.jsx("code",{children:"input.*"})," are in scope."]}),E&&E.line===void 0&&e.jsx("p",{"data-source-error":!0,className:"whitespace-pre-wrap rounded border border-red-500/40 bg-red-500/10 px-2 py-1 font-mono text-[11px] text-red-300",children:`${E.message}${E.bar===void 0?"":` (bar ${E.bar})`}`}),A&&e.jsx("p",{"data-source-notice":!0,className:"text-[11px] text-muted-foreground",children:A}),c!==null&&e.jsx("section",{"data-source-output":!0,"aria-label":"Script output",className:"max-h-28 shrink-0 overflow-auto rounded border border-border bg-background px-2 py-1 font-mono text-[11px] text-muted-foreground",children:c.length===0?e.jsx("p",{children:"No console output."}):c.map((t,p)=>e.jsx("div",{children:t},p))})]}),e.jsxs("aside",{className:"flex w-60 shrink-0 flex-col overflow-hidden rounded border border-border",children:[e.jsx("div",{className:"border-b border-border px-2 py-1 text-[10px] font-semibold uppercase tracking-wider text-muted-foreground",children:"Versions"}),e.jsxs("div",{className:"min-h-0 flex-1 space-y-0.5 overflow-y-auto p-1",children:[N.length===0&&e.jsx("p",{className:"px-1 py-2 text-[11px] text-muted-foreground",children:"Every save keeps a version."}),[...N].reverse().map(t=>e.jsxs("div",{"data-script-version":t.number,className:"rounded px-1.5 py-1 text-[11px] text-muted-foreground hover:bg-secondary",children:[e.jsxs("div",{className:"flex items-center gap-1",children:[e.jsxs("button",{type:"button","data-restore-version":t.number,title:`Restore version ${t.number}`,onClick:()=>X(t),className:"min-w-0 flex-1 truncate text-left hover:text-foreground",children:["#",t.number," · ",t.author," · ",$(t)]}),Y===t.number&&e.jsx("span",{"data-applied-version":t.number,className:"rounded bg-emerald-500/15 px-1 text-[9px] font-medium uppercase text-emerald-400",children:"applied"})]}),t.label&&e.jsx("div",{"data-version-label":!0,className:"truncate text-[10px] text-primary",children:t.label}),t.message&&e.jsx("div",{"data-script-message":!0,className:"truncate text-[10px] text-foreground/70",children:t.message}),e.jsx("input",{"aria-label":`Tag version ${t.number}`,value:t.label??"",onChange:p=>je(t.number,p.target.value),placeholder:"tag",className:"mt-0.5 w-full rounded border border-border/60 bg-transparent px-1 py-0.5 text-[10px] text-foreground"})]},t.number))]})]})]}),N.length>0&&e.jsxs("section",{"data-script-diff":!0,className:"flex max-h-48 min-h-0 shrink-0 flex-col overflow-hidden rounded border border-border",children:[e.jsxs("div",{className:"flex items-center gap-2 border-b border-border px-2 py-1 text-[10px] text-muted-foreground",children:[e.jsx("span",{className:"font-semibold uppercase tracking-wider",children:"Diff"}),e.jsx("select",{"aria-label":"Diff base version",value:le??"",onChange:t=>W(Number(t.target.value)),className:"rounded border border-border bg-secondary px-1 py-0.5 text-[10px] text-foreground",children:N.map(t=>e.jsxs("option",{value:t.number,children:["#",t.number]},t.number))}),e.jsx("span",{children:"vs"}),e.jsx("select",{"aria-label":"Diff against version",value:ne??"",onChange:t=>B(Number(t.target.value)),className:"rounded border border-border bg-secondary px-1 py-0.5 text-[10px] text-foreground",children:N.map(t=>e.jsxs("option",{value:t.number,children:["#",t.number]},t.number))})]}),e.jsx("div",{className:"min-h-0 flex-1 overflow-auto py-1 font-mono text-[11px] leading-5",children:ke.map((t,p)=>e.jsxs("div",{"data-diff-line":t.kind,"data-diff-added":t.kind==="added"?"":void 0,"data-diff-removed":t.kind==="removed"?"":void 0,className:t.kind==="added"?"bg-emerald-500/10 px-2 text-emerald-300":t.kind==="removed"?"bg-red-500/10 px-2 text-red-300":"px-2 text-muted-foreground",children:[t.kind==="added"?"+ ":t.kind==="removed"?"- ":"  ",t.text]},p))})]})]})})}function ot(s){if(s==null)return"";const n=new Date(s),l=b=>String(b).padStart(2,"0");return`${n.getFullYear()}-${l(n.getMonth()+1)}-${l(n.getDate())}T${l(n.getHours())}:${l(n.getMinutes())}`}function lt({instance:s,timeframe:n,onUpdate:l,onClose:b,alert:o}){const h=fe(s.type),[m,i]=u.useState((o==null?void 0:o.condition)??"crossingUp"),[C,H]=u.useState((o==null?void 0:o.value)??0),[d,g]=u.useState((o==null?void 0:o.interval)??n),[T,E]=u.useState(ot(o==null?void 0:o.expiration)),[k,A]=u.useState((o==null?void 0:o.message)??"");if(!h)return null;const L=()=>{const c={id:(o==null?void 0:o.id)??Me(),condition:m,value:C,interval:d,expiration:T?new Date(T).getTime():null,message:k,createdAt:(o==null?void 0:o.createdAt)??Date.now()},V=(s.alerts??[]).filter(f=>f.id!==c.id);l({alerts:[...V,c]}),b()};return e.jsxs(oe,{title:`Add alert — ${h.label}`,onClose:b,children:[e.jsxs("div",{className:"space-y-2 text-[11px] text-muted-foreground",children:[e.jsxs("label",{className:"flex items-center justify-between gap-2",children:["Condition",e.jsx("select",{value:m,onChange:c=>i(c.target.value),className:"rounded border border-border bg-secondary px-1 py-0.5 text-foreground",children:Object.keys(de).map(c=>e.jsx("option",{value:c,children:de[c]},c))})]}),e.jsxs("label",{className:"flex items-center justify-between gap-2",children:["Value",e.jsx("input",{type:"number",value:C,onChange:c=>H(Number(c.target.value)),className:"w-24 rounded border border-border bg-secondary px-1 py-0.5 text-right text-foreground"})]}),e.jsxs("label",{className:"flex items-center justify-between gap-2",children:["Interval",e.jsx("select",{value:d,onChange:c=>g(c.target.value),className:"rounded border border-border bg-secondary px-1 py-0.5 text-foreground",children:Ne.map(c=>e.jsx("option",{value:c,children:c},c))})]}),e.jsxs("label",{className:"flex items-center justify-between gap-2",children:["Expiration",e.jsx("input",{type:"datetime-local",value:T,onChange:c=>E(c.target.value),className:"rounded border border-border bg-secondary px-1 py-0.5 text-foreground"})]}),e.jsxs("label",{className:"flex items-center justify-between gap-2",children:["Message",e.jsx("input",{value:k,onChange:c=>A(c.target.value),placeholder:"optional",className:"w-40 rounded border border-border bg-secondary px-1 py-0.5 text-foreground"})]}),e.jsx("p",{className:"text-[10px] text-muted-foreground/70",children:"Open-ended when expiration is empty. Alerts evaluate on closed bars."})]}),e.jsxs("div",{className:"mt-3 flex justify-end gap-2",children:[e.jsx("button",{type:"button",onClick:b,className:"rounded border border-border px-2 py-1 text-[11px]",children:"Cancel"}),e.jsx("button",{type:"button",onClick:L,className:"rounded bg-primary px-2 py-1 text-[11px] font-medium text-primary-foreground",children:o?"Save":"Create"})]})]})}function nt({instances:s,onUpdate:n,onRemove:l,onClose:b}){return e.jsx(oe,{title:"Indicator object tree",onClose:b,children:e.jsxs("div",{className:"space-y-0.5",children:[s.map(o=>{const h=q(o.type);return h?e.jsxs("div",{className:"flex items-center gap-2 rounded px-1 py-1 text-[11px] hover:bg-secondary",style:{paddingLeft:o.parentUid?20:4},children:[e.jsx("span",{className:"h-2 w-2 rounded-full",style:{backgroundColor:h.color}}),e.jsx("span",{className:"flex-1 truncate",children:h.label}),e.jsx("button",{type:"button",title:"Visibility",onClick:()=>n(o.uid,{visible:o.visible===!1?void 0:!1}),className:"text-muted-foreground hover:text-foreground",children:o.visible===!1?e.jsx(ee,{className:"h-3 w-3"}):e.jsx(te,{className:"h-3 w-3"})}),e.jsx("button",{type:"button",title:"Remove",onClick:()=>l(o.uid),className:"text-muted-foreground hover:text-foreground",children:e.jsx(se,{className:"h-3 w-3"})})]},o.uid):null}),s.length===0&&e.jsx("p",{className:"text-[11px] text-muted-foreground",children:"No indicators."})]})})}function at({uid:s}){const n=Ve(s);if(!n)return null;const l=`${n.kind}: ${n.message}${n.bar===void 0?"":` (bar ${n.bar})`}`;return e.jsx("span",{"data-script-error":s,title:l,className:"rounded bg-red-500/15 px-1 text-[9px] font-medium uppercase text-red-400",children:n.kind})}function oe({title:s,onClose:n,children:l,full:b}){return u.useEffect(()=>{const o=h=>h.key==="Escape"&&n();return window.addEventListener("keydown",o),()=>window.removeEventListener("keydown",o)},[n]),e.jsx("div",{className:"pointer-events-auto fixed inset-0 z-[80] flex items-center justify-center bg-black/50 p-6",children:e.jsxs("div",{className:re("rounded-lg border border-border bg-card p-3 shadow-2xl",b?"flex h-[85vh] w-[min(1100px,92vw)] flex-col overflow-hidden":"max-h-[85vh] w-[340px] overflow-y-auto"),children:[e.jsxs("div",{className:"mb-2 flex items-center justify-between gap-2",children:[e.jsx("h3",{className:"text-xs font-semibold text-foreground",children:s}),e.jsx("button",{type:"button",onClick:n,className:"text-muted-foreground hover:text-foreground",children:e.jsx(Je,{className:"h-4 w-4"})})]}),l]})})}function dt({anchors:s,instances:n,timeframe:l,chartRef:b,candles:o,replayCandles:h,onUpdate:m,onRemove:i,onAdd:C,onDuplicate:H,onReorder:d,onOpenSettings:g}){const T=u.useRef(null),E=st(s,b,T),[k,A]=u.useState(0);u.useEffect(()=>Se(()=>A(r=>r+1)),[]);const[L,c]=u.useState({}),[V,f]=u.useState(null),[D,N]=u.useState(null),[F,Y]=u.useState(null),[G,O]=u.useState(!1),W=u.useMemo(()=>{const r=new Map;for(const x of n){const v=Ce(n,x);if(x.visible===!1||v.visible===!1||!Le(v,l)||!q(x.type))continue;const S=q(v.type),$=(S==null?void 0:S.pane)==="overlay"&&!v.pane?we:v.uid,X=r.get($)??[];X.push(x),r.set($,X)}return r},[n,l]),I=(r,x)=>m==null?void 0:m(r,x),B=n.find(r=>r.uid===D),P=n.find(r=>r.uid===F);u.useEffect(()=>{if(m)for(const r of n){if(!He(r))continue;const x={},v=Te(r.uid);if(v&&r.style){const S=Object.fromEntries(Object.entries(r.style).filter(([$])=>v.has($)));Object.keys(S).length!==Object.keys(r.style).length&&(x.style=S)}const a=Ee(r.uid);if(a&&r.objects){const S=Object.fromEntries(Object.entries(r.objects).filter(([$])=>a.has($)));Object.keys(S).length!==Object.keys(r.objects).length&&(x.objects=S)}(x.style!==void 0||x.objects!==void 0)&&m(r.uid,x)}},[n,k,m]);const z=r=>{const x=r.intervals,v=r.pinScale??"right";return e.jsxs(e.Fragment,{children:[e.jsx("div",{className:"pointer-events-auto fixed inset-0 z-40",onClick:()=>f(null)}),e.jsxs("div",{className:"pointer-events-auto absolute right-0 top-full z-50 w-52 rounded border border-border bg-card py-1 shadow-xl",children:[e.jsx(j,{icon:e.jsx(Ye,{className:"h-3 w-3"}),label:"Add alert…",onClick:()=>{Y(r.uid),f(null)}}),C&&e.jsx(K,{icon:e.jsx(he,{className:"h-3 w-3"}),label:"Add indicator on indicator",children:De.map(a=>e.jsx(j,{label:a.label,onClick:()=>{C(a.type,r.uid),f(null)}},a.type))}),e.jsxs(K,{icon:e.jsx(Ge,{className:"h-3 w-3"}),label:"Visual order",children:[e.jsx(j,{label:"Bring to front",onClick:()=>{d==null||d(r.uid,"front"),f(null)}}),e.jsx(j,{label:"Send to back",onClick:()=>{d==null||d(r.uid,"back"),f(null)}}),e.jsx(j,{label:"Bring forward",onClick:()=>{d==null||d(r.uid,"forward"),f(null)}}),e.jsx(j,{label:"Send backward",onClick:()=>{d==null||d(r.uid,"backward"),f(null)}})]}),e.jsx(K,{icon:e.jsx(te,{className:"h-3 w-3"}),label:"Visibility on intervals",children:tt.map(a=>e.jsx(j,{label:a.label,checked:((x==null?void 0:x.mode)??"all")===a.mode,onClick:()=>{I(r.uid,{intervals:{mode:a.mode,base:l}}),f(null)}},a.mode))}),e.jsxs(K,{icon:e.jsx(Xe,{className:"h-3 w-3"}),label:"Move to",children:[e.jsx(j,{label:"Panel above",checked:r.pane==="above",onClick:()=>{I(r.uid,{pane:"above"}),f(null)}}),e.jsx(j,{label:"Panel below",checked:r.pane==="below",onClick:()=>{I(r.uid,{pane:"below"}),f(null)}})]}),e.jsx(K,{icon:e.jsx(qe,{className:"h-3 w-3"}),label:`Pin to scale (now ${be[v]})`,children:["right","newRight","newLeft","none"].map(a=>e.jsx(j,{label:be[a],checked:v===a,onClick:()=>{I(r.uid,{pinScale:a}),f(null)}},a))}),e.jsx(j,{icon:e.jsx(We,{className:"h-3 w-3"}),label:"Move tables to bottom panel",hint:"This indicator has no data table (yet)",disabled:!0}),e.jsx("div",{className:"my-1 border-t border-border"}),e.jsx(j,{icon:e.jsx(Qe,{className:"h-3 w-3"}),label:"Source code…",onClick:()=>{N(r.uid),f(null)}}),e.jsx(j,{icon:e.jsx(Ze,{className:"h-3 w-3"}),label:"Copy",onClick:()=>{H==null||H(r.uid),f(null)}}),e.jsx(j,{icon:e.jsx(ee,{className:"h-3 w-3"}),label:"Hide",onClick:()=>{I(r.uid,{visible:!1}),f(null)}}),e.jsx(j,{icon:e.jsx(se,{className:"h-3 w-3"}),label:"Remove",onClick:()=>{i==null||i(r.uid),f(null)}}),e.jsx(j,{icon:e.jsx(he,{className:"h-3 w-3"}),label:"Object tree",onClick:()=>{O(!0),f(null)}}),e.jsx(j,{icon:e.jsx(me,{className:"h-3 w-3"}),label:"Settings",onClick:()=>{g==null||g(r.uid),f(null)}})]})]})};return e.jsxs("div",{ref:T,className:"pointer-events-none absolute inset-0 z-10","data-indicator-legends":!0,children:[s.map(r=>{const x=W.get(r.key);if(!x||x.length===0)return null;const v=L[r.key]??!1;return e.jsx("div",{className:"absolute left-3 w-72",style:{top:E[r.key]??0},children:e.jsxs("div",{className:"flex items-start gap-1",children:[e.jsx("button",{type:"button",title:v?"Expand indicators":"Collapse indicators",onClick:()=>c(a=>({...a,[r.key]:!v})),className:"pointer-events-auto mt-0.5 rounded p-0.5 text-muted-foreground hover:bg-secondary hover:text-foreground",children:v?e.jsx(ge,{className:"h-3 w-3"}):e.jsx(ze,{className:"h-3 w-3"})}),!v&&e.jsx("div",{className:"min-w-0 space-y-0.5",children:x.map(a=>{const S=q(a.type);if(!S)return null;const $=V===a.uid;return e.jsxs("div",{"data-indicator-row":!0,className:"group/row pointer-events-auto relative -ml-1 flex h-5 items-center gap-1 whitespace-nowrap rounded px-1.5 text-[11px] hover:bg-secondary/50",children:[e.jsx("span",{className:"h-1.5 w-1.5 shrink-0 rounded-full",style:{backgroundColor:S.color}}),e.jsx("button",{type:"button",onClick:()=>g==null?void 0:g(a.uid),className:re("max-w-[170px] truncate hover:underline",a.visible===!1?"text-muted-foreground line-through":"text-foreground/90"),children:S.label}),(a.type===ve||a.source)&&e.jsx(at,{uid:a.uid}),e.jsxs("span",{className:"hidden items-center gap-0.5 group-hover/row:flex group-focus-within/row:flex",children:[e.jsx(J,{title:a.visible===!1?"Show":"Hide",onClick:()=>I(a.uid,{visible:a.visible===!1?void 0:!1}),children:a.visible===!1?e.jsx(ee,{className:"h-3 w-3"}):e.jsx(te,{className:"h-3 w-3"})}),e.jsx(J,{title:"Settings",onClick:()=>g==null?void 0:g(a.uid),children:e.jsx(me,{className:"h-3 w-3"})}),e.jsx(J,{title:"Source code",onClick:()=>N(a.uid),children:e.jsx(Re,{className:"h-3 w-3"})}),e.jsx(J,{title:"Remove",onClick:()=>i==null?void 0:i(a.uid),children:e.jsx(se,{className:"h-3 w-3"})}),e.jsx(J,{title:"More",onClick:()=>f($?null:a.uid),children:e.jsx(Ke,{className:"h-3 w-3"})})]}),$&&z(a)]},a.uid)})})]})},r.key)}),B&&e.jsx(rt,{instance:B,candles:o,replayCandles:h,onUpdate:r=>m==null?void 0:m(B.uid,r),onClose:()=>N(null)},B.uid),P&&e.jsx(lt,{instance:P,timeframe:l,onUpdate:r=>m==null?void 0:m(P.uid,r),onClose:()=>Y(null)},P.uid),G&&e.jsx(nt,{instances:n,onUpdate:(r,x)=>m==null?void 0:m(r,x),onRemove:r=>i==null?void 0:i(r),onClose:()=>O(!1)})]})}function J({title:s,onClick:n,children:l}){return e.jsx("button",{type:"button",title:s,onClick:n,className:"pointer-events-auto rounded p-0.5 text-muted-foreground hover:bg-secondary hover:text-foreground",children:l})}export{lt as AlertDialog,dt as IndicatorLegends,rt as SourceDialog};

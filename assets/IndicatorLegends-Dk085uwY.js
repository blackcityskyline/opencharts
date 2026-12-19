import{r as m,j as e}from"./vendor-react-BS8e7wcA.js";import{z as he,A as ne,E as ge,F as we,G as ye,I as je,J as R,c as U,S as xe,K as Ne,L as ke,M as I,N as q,P as Se,Q as Ce,R as Le,U as He,V as Te,W as ie,X as G,Y as X,Z as ce,$ as $e,a0 as Ie}from"./index-B0w33_9t.js";import{g as fe,r as Ae,ac as W,ad as Q,ae as ue,af as Ee,o as Z,ag as Me,X as Ve,n as De,q as de,O as Be,ah as Pe,ai as _e,aj as Fe,ak as ze,j as Ke}from"./vendor-icons-zNggbH0e.js";function Oe(s){return s.params.length===0?"":`  inputs: {
${s.params.map(a=>{const p=!Number.isInteger(a.default)||a.step!==void 0&&a.step<1,r=[];return a.min!==void 0&&r.push(`min: ${a.min}`),a.max!==void 0&&r.push(`max: ${a.max}`),a.step!==void 0&&r.push(`step: ${a.step}`),r.push(`label: ${JSON.stringify(a.label)}`),`    ${a.key}: input.${p?"float":"int"}(${a.default}, { ${r.join(", ")} })`}).join(`,
`)}
  },
`}function g(s,n,a,p){return`indicator({
  id: ${JSON.stringify(s.id)},
  name: ${JSON.stringify(s.label)},
  overlay: ${s.pane==="overlay"},
${Oe(s)}  plots: {
${n}
  },
  setup(c) {
${a}
  },
  bar(c, s) {
${p}
  },
});
`}function pe(s){switch(s.id){case"SMA":return g(s,'    sma: { title: "SMA", kind: "line", color: "#f0b90b" }',"    return { sma: c.ta.sma(c.close, c.inputs.period) };",'    c.plot("sma", s.sma.at(0));');case"EMA":return g(s,'    ema: { title: "EMA", kind: "line", color: "#e377c2" }',"    return { ema: c.ta.ema(c.close, c.inputs.period) };",'    c.plot("ema", s.ema.at(0));');case"RSI":return g(s,'    rsi: { title: "RSI", kind: "line", color: "#8884d8" }',"    return { rsi: c.ta.rsi(c.close, c.inputs.period) };",`    c.plot("rsi", s.rsi.at(0));
    c.hline(70, { color: "#555", lineStyle: "dashed" });
    c.hline(30, { color: "#555", lineStyle: "dashed" });`);case"MACD":return g(s,`    macd: { kind: "line", color: "#2196f3" },
    signal: { kind: "line", color: "#ff9800" },
    histogram: { kind: "histogram", color: "#26a69a" }`,`    const fast = c.ta.ema(c.close, c.inputs.fast);
    const slow = c.ta.ema(c.close, c.inputs.slow);
    const line = c.derive(() => fast.at(0) - slow.at(0));
    const signal = c.ta.ema(line, c.inputs.signal);
    const histogram = c.derive(() => line.at(0) - signal.at(0));
    return { line, signal, histogram };`,`    c.plot("macd", s.line.at(0));
    c.plot("signal", s.signal.at(0));
    const v = s.histogram.at(0);
    c.plot("histogram", v, { color: v >= 0 ? "#26a69a99" : "#ef535099" });`);case"BOLL":return g(s,`    upper: { kind: "line", color: "#26a69a80" },
    middle: { kind: "line", color: "#26a69a" },
    lower: { kind: "line", color: "#26a69a80" }`,`    const middle = c.ta.sma(c.close, c.inputs.period);
    const deviation = c.ta.stdev(c.close, c.inputs.period);
    return { middle, deviation };`,`    const middle = s.middle.at(0);
    const offset = s.deviation.at(0) * c.inputs.stdDev;
    c.plot("middle", middle);
    c.plot("upper", middle + offset);
    c.plot("lower", middle - offset);`);case"ATR":return g(s,'    atr: { kind: "line", color: "#ff7043" }',"    return { atr: c.ta.atr(c.high, c.low, c.close, c.inputs.period) };",'    c.plot("atr", s.atr.at(0));');case"STOCH":return g(s,`    k: { kind: "line", color: "#ab47bc" },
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
    c.plot("d", s.d.at(0));`);case"VWAP":return g(s,'    vwap: { kind: "line", color: "#42a5f5", width: 2, lineStyle: "dashed" }',"    return { priceVolume: c.var(0), volume: c.var(0) };",`    const typical = (c.high.at(0) + c.low.at(0) + c.close.at(0)) / 3;
    const volume = Number.isFinite(c.volume.at(0)) && c.volume.at(0) > 0 ? c.volume.at(0) : 0;
    s.priceVolume.value += typical * volume;
    s.volume.value += volume;
    c.plot("vwap", s.volume.value > 0 ? s.priceVolume.value / s.volume.value : typical);`);case"VOL":return g(s,`    up: { kind: "histogram", color: "#26a69a99" },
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
    }`);case"TT_EMA":return g(s,`    ema1: { kind: "line", color: "#48464664" },
    ema2: { kind: "line", color: "#2195f323" },
    ema3: { kind: "line", color: "#48ac4b1a" }`,`    return {
      ema1: c.ta.ema(c.ohlc4, c.inputs.length1),
      ema2: c.ta.ema(c.ohlc4, c.inputs.length2),
      ema3: c.ta.ema(c.ohlc4, c.inputs.length3),
    };`,`    if (c.inputs.show1) c.plot("ema1", s.ema1.at(0));
    if (c.inputs.show2) c.plot("ema2", s.ema2.at(0));
    if (c.inputs.show3) c.plot("ema3", s.ema3.at(0));`);case"TT_KC":return g(s,`    upper: { kind: "line", color: "#2962ff" },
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
    c.plot("lower", basis - range * mult);`);case"TT_FRACTALS":return g(s,"",`    const promoted = (entries) => {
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
    }`);case"TT_310":return g(s,`    histogram: { kind: "histogram", color: "#2e7d32" },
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
    c.hline(0, { color: "#888", lineStyle: "solid" });`);case"TT_RSI_DIV":return g(s,`    rsi: { kind: "line", color: "#7e57c2" },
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
    }`);case"SDK_SCRIPT":return g(s,'    sma: { kind: "line", color: "#8b5cf6" }',"    return { sma: c.ta.sma(c.close, 20) };",'    c.plot("sma", s.sma.at(0));');default:return g(s,'    line: { kind: "line" }',"    return { line: c.ta.sma(c.close, 20) };",'    c.plot("line", s.line.at(0));')}}const be="__price",Re=[{mode:"currentAndAbove",label:"Current interval and above"},{mode:"currentAndBelow",label:"Current and below"},{mode:"currentOnly",label:"Current only"},{mode:"all",label:"All intervals"}],me={right:"right scale",newRight:"new right scale",newLeft:"new left scale",none:"no scale"};function Ye(s,n,a){const[p,r]=m.useState({});return m.useLayoutEffect(()=>{const l=n.current,x=a.current;if(!l||!x)return;const w=()=>{var k,c;const f=x.getBoundingClientRect(),j=(k=x.parentElement)==null?void 0:k.querySelector("[data-chart-legend-header]"),S={[be]:j?j.getBoundingClientRect().bottom-f.top+4:42},L=l.panes(),N=[];let T=0;for(let u=0;u<L.length;u++)N[u]=T,T+=((c=L[u])==null?void 0:c.getHeight())??0;for(const u of s)u.placement!=="overlay"&&(S[u.key]=(N[u.pane.paneIndex()]??0)+4);r(S)};w();const h=new ResizeObserver(w);h.observe(x);for(const f of s){const j=f.pane.getHTMLElement();j&&h.observe(j)}return window.addEventListener("resize",w),()=>{h.disconnect(),window.removeEventListener("resize",w)}},[s,n,a]),p}function v({icon:s,label:n,hint:a,onClick:p,checked:r,disabled:l}){return e.jsxs("button",{type:"button",disabled:l,title:a,onClick:p,className:U("flex w-full items-center gap-2 px-2 py-1 text-left text-[11px] hover:bg-secondary",l?"cursor-default text-muted-foreground/50":"text-foreground"),children:[e.jsx("span",{className:"flex h-3.5 w-3.5 items-center justify-center opacity-70",children:s??(r?"✓":null)}),e.jsx("span",{className:"flex-1 truncate",children:n})]})}function z({label:s,icon:n,children:a}){return e.jsxs("div",{className:"group/sub relative",children:[e.jsxs("button",{type:"button",className:"flex w-full items-center gap-2 px-2 py-1 text-left text-[11px] text-foreground hover:bg-secondary",children:[e.jsx("span",{className:"flex h-3.5 w-3.5 items-center justify-center opacity-70",children:n}),e.jsx("span",{className:"flex-1 truncate",children:s}),e.jsx(fe,{className:"h-3 w-3 opacity-60"})]}),e.jsx("div",{className:"invisible absolute left-full top-0 z-50 min-w-48 rounded border border-border bg-card py-1 shadow-xl group-focus-within/sub:visible group-hover/sub:visible",children:a})]})}function Je({instance:s,onUpdate:n,onClose:a}){var le,ae;const p=he(s.type),r=s.type===xe,l=r?s.uid:p?Ne(p.id):s.uid,[x,w]=m.useState(()=>{var d;const t=(d=ke().find(C=>C.id===l))==null?void 0:d.source;return t!==void 0?t:s.source!==void 0?s.source:r?"":p?pe(p):""}),[h,f]=m.useState(""),[j,S]=m.useState(null),[L,N]=m.useState(null),[T,k]=m.useState(!1),[c,u]=m.useState(()=>I(l)),[A,V]=m.useState(()=>q(l)),[D,Y]=m.useState(null),[B,J]=m.useState(null),H=m.useRef(null);if(!p)return null;const P=x.split(`
`).length,_=t=>{const d=/\boverlay\s*:\s*(true|false)\b/.exec(t);return d?d[1]==="false"?"below":void 0:null},F=()=>{u(I(l)),V(q(l))},o=()=>{var M;const t=((M=I(l).at(-1))==null?void 0:M.number)??0;G({id:l,name:X(x,p.label),source:x,message:h.trim()||void 0});const d=I(l),C=d.at(-1);u(d),V(q(l)),f(""),S(null),k(!0),N(C&&C.number>t?`Saved version #${C.number} as a draft. Apply it to run it on the chart.`:"No changes to save.")},b=()=>{let t=I(l).at(-1);if((!t||t.source!==x)&&(G({id:l,name:X(x,p.label),source:x,message:h.trim()||void 0}),f(""),t=I(l).at(-1)),!t)return;ce(l,t.number),F();const d=_(t.source);n(d===null?{source:t.source}:{source:t.source,pane:d}),S(null),k(!1),N(`Applied version #${t.number}.`)},y=()=>{k(!1),N("Running…"),Te(x,ie(s.uid),s.params).then(t=>{const d=t.ok?null:t.error??{message:"failed"};S(d?`${d.message}${d.bar===void 0?"":` (bar ${d.bar})`}`:null),N(d?null:`Ran on ${ie(s.uid).length} bars, ${Object.keys(t.plots).length} plot(s).`)})},i=t=>t.at>0?new Date(t.at).toLocaleString():"unknown time",$=t=>{var M;const d=((M=I(l).at(-1))==null?void 0:M.number)??0,C=$e(l,t.number);w(t.source),S(null),k(!1),F(),N(C&&C.number>d?`Restored version #${t.number} as version #${C.number}. Apply it to run it.`:`Version #${t.number} is already the latest draft.`)},E=(t,d)=>{Ie(l,t,d),u(I(l))},O=()=>{const t=r?"":pe(p);w(t),n({source:void 0,pane:void 0}),G({id:l,name:X(t,p.label),source:t}),ce(l,null),F(),S(null),N(r?"Cleared the script.":"Restored the built-in source."),k(!1)},te=D!==null&&c.some(t=>t.number===D)?D:(le=c[0])==null?void 0:le.number,se=B!==null&&c.some(t=>t.number===B)?B:(ae=c.at(-1))==null?void 0:ae.number,re=c.find(t=>t.number===te),oe=c.find(t=>t.number===se),ve=re&&oe?Se(re.source,oe.source):[];return e.jsx(ee,{title:`${p.label} source`,onClose:a,full:!0,children:e.jsxs("div",{className:"flex min-h-0 flex-1 flex-col gap-2",children:[e.jsxs("div",{className:"flex flex-wrap items-center gap-2",children:[e.jsx("button",{type:"button",onClick:y,className:"rounded border border-border px-2 py-1 text-[11px]",children:"Run"}),e.jsx("button",{type:"button",onClick:o,className:"rounded border border-border px-2 py-1 text-[11px]",children:"Save"}),e.jsx("button",{type:"button",onClick:b,className:"rounded bg-primary px-2 py-1 text-[11px] font-medium text-primary-foreground",children:"Apply"}),e.jsx("button",{type:"button",onClick:O,className:"rounded border border-border px-2 py-1 text-[11px]",children:"Reset"}),e.jsx("button",{type:"button",onClick:()=>navigator.clipboard.writeText(x),className:"rounded border border-border px-2 py-1 text-[11px]",children:"Copy"}),e.jsx("input",{"aria-label":"Version message",value:h,onChange:t=>f(t.target.value),placeholder:"Version message",className:"w-40 rounded border border-border bg-secondary px-1.5 py-1 text-[11px] text-foreground"}),e.jsx("span",{className:"text-[11px] text-muted-foreground",children:T?"Saved.":"Tab inserts spaces, Ctrl/Cmd+S saves, Esc closes."})]}),e.jsxs("div",{className:"flex min-h-0 flex-1 gap-2",children:[e.jsxs("div",{className:"flex min-h-0 flex-1 flex-col gap-1",children:[e.jsxs("div",{"data-source-editor":!0,className:"flex min-h-0 flex-1 overflow-hidden rounded border border-border bg-background",children:[e.jsx("div",{className:"w-10 shrink-0 select-none overflow-hidden border-r border-border/40 py-2 pr-2 text-right font-mono text-[11px] leading-5 text-muted-foreground/50",children:e.jsx("div",{ref:H,children:Array.from({length:P},(t,d)=>e.jsx("div",{children:d+1},d))})}),e.jsx("textarea",{ref:void 0,value:x,onChange:t=>{w(t.target.value),k(!1),N(null)},onScroll:t=>{H.current&&(H.current.style.transform=`translateY(-${t.currentTarget.scrollTop}px)`)},onKeyDown:t=>{if(t.key==="Tab"){t.preventDefault();const d=t.currentTarget,C=d.selectionStart,M=d.selectionEnd;w(x.slice(0,C)+"  "+x.slice(M)),requestAnimationFrame(()=>{d.selectionStart=d.selectionEnd=C+2});return}(t.metaKey||t.ctrlKey)&&t.key.toLowerCase()==="s"&&(t.preventDefault(),o())},"aria-label":"Indicator source",spellCheck:!1,wrap:"off",className:"flex-1 resize-none bg-transparent py-2 pl-2 pr-3 font-mono text-[11px] leading-5 text-foreground outline-none"})]}),e.jsxs("p",{className:"text-[11px] text-muted-foreground",children:["SDK script"," ",e.jsx("code",{children:"indicator({ ... })"}),". Runs only in the sandbox;"," ",e.jsx("code",{children:"c.ta"}),", ",e.jsx("code",{children:"c.plot"}),", ",e.jsx("code",{children:"c.mark"})," and"," ",e.jsx("code",{children:"input.*"})," are in scope."]}),j&&e.jsx("p",{"data-source-error":!0,className:"whitespace-pre-wrap rounded border border-red-500/40 bg-red-500/10 px-2 py-1 font-mono text-[11px] text-red-300",children:j}),L&&e.jsx("p",{"data-source-notice":!0,className:"text-[11px] text-muted-foreground",children:L})]}),e.jsxs("aside",{className:"flex w-60 shrink-0 flex-col overflow-hidden rounded border border-border",children:[e.jsx("div",{className:"border-b border-border px-2 py-1 text-[10px] font-semibold uppercase tracking-wider text-muted-foreground",children:"Versions"}),e.jsxs("div",{className:"min-h-0 flex-1 space-y-0.5 overflow-y-auto p-1",children:[c.length===0&&e.jsx("p",{className:"px-1 py-2 text-[11px] text-muted-foreground",children:"Every save keeps a version."}),[...c].reverse().map(t=>e.jsxs("div",{"data-script-version":t.number,className:"rounded px-1.5 py-1 text-[11px] text-muted-foreground hover:bg-secondary",children:[e.jsxs("div",{className:"flex items-center gap-1",children:[e.jsxs("button",{type:"button","data-restore-version":t.number,title:`Restore version ${t.number}`,onClick:()=>$(t),className:"min-w-0 flex-1 truncate text-left hover:text-foreground",children:["#",t.number," · ",t.author," · ",i(t)]}),A===t.number&&e.jsx("span",{"data-applied-version":t.number,className:"rounded bg-emerald-500/15 px-1 text-[9px] font-medium uppercase text-emerald-400",children:"applied"})]}),t.label&&e.jsx("div",{"data-version-label":!0,className:"truncate text-[10px] text-primary",children:t.label}),t.message&&e.jsx("div",{"data-script-message":!0,className:"truncate text-[10px] text-foreground/70",children:t.message}),e.jsx("input",{"aria-label":`Tag version ${t.number}`,value:t.label??"",onChange:d=>E(t.number,d.target.value),placeholder:"tag",className:"mt-0.5 w-full rounded border border-border/60 bg-transparent px-1 py-0.5 text-[10px] text-foreground"})]},t.number))]})]})]}),c.length>0&&e.jsxs("section",{"data-script-diff":!0,className:"flex max-h-48 min-h-0 shrink-0 flex-col overflow-hidden rounded border border-border",children:[e.jsxs("div",{className:"flex items-center gap-2 border-b border-border px-2 py-1 text-[10px] text-muted-foreground",children:[e.jsx("span",{className:"font-semibold uppercase tracking-wider",children:"Diff"}),e.jsx("select",{"aria-label":"Diff base version",value:te??"",onChange:t=>Y(Number(t.target.value)),className:"rounded border border-border bg-secondary px-1 py-0.5 text-[10px] text-foreground",children:c.map(t=>e.jsxs("option",{value:t.number,children:["#",t.number]},t.number))}),e.jsx("span",{children:"vs"}),e.jsx("select",{"aria-label":"Diff against version",value:se??"",onChange:t=>J(Number(t.target.value)),className:"rounded border border-border bg-secondary px-1 py-0.5 text-[10px] text-foreground",children:c.map(t=>e.jsxs("option",{value:t.number,children:["#",t.number]},t.number))})]}),e.jsx("div",{className:"min-h-0 flex-1 overflow-auto py-1 font-mono text-[11px] leading-5",children:ve.map((t,d)=>e.jsxs("div",{"data-diff-line":t.kind,"data-diff-added":t.kind==="added"?"":void 0,"data-diff-removed":t.kind==="removed"?"":void 0,className:t.kind==="added"?"bg-emerald-500/10 px-2 text-emerald-300":t.kind==="removed"?"bg-red-500/10 px-2 text-red-300":"px-2 text-muted-foreground",children:[t.kind==="added"?"+ ":t.kind==="removed"?"- ":"  ",t.text]},d))})]})]})})}function qe(s){if(s==null)return"";const n=new Date(s),a=p=>String(p).padStart(2,"0");return`${n.getFullYear()}-${a(n.getMonth()+1)}-${a(n.getDate())}T${a(n.getHours())}:${a(n.getMinutes())}`}function Ge({instance:s,timeframe:n,onUpdate:a,onClose:p,alert:r}){const l=he(s.type),[x,w]=m.useState((r==null?void 0:r.condition)??"crossingUp"),[h,f]=m.useState((r==null?void 0:r.value)??0),[j,S]=m.useState((r==null?void 0:r.interval)??n),[L,N]=m.useState(qe(r==null?void 0:r.expiration)),[T,k]=m.useState((r==null?void 0:r.message)??"");if(!l)return null;const c=()=>{const u={id:(r==null?void 0:r.id)??Ce(),condition:x,value:h,interval:j,expiration:L?new Date(L).getTime():null,message:T,createdAt:(r==null?void 0:r.createdAt)??Date.now()},A=(s.alerts??[]).filter(V=>V.id!==u.id);a({alerts:[...A,u]}),p()};return e.jsxs(ee,{title:`Add alert — ${l.label}`,onClose:p,children:[e.jsxs("div",{className:"space-y-2 text-[11px] text-muted-foreground",children:[e.jsxs("label",{className:"flex items-center justify-between gap-2",children:["Condition",e.jsx("select",{value:x,onChange:u=>w(u.target.value),className:"rounded border border-border bg-secondary px-1 py-0.5 text-foreground",children:Object.keys(ne).map(u=>e.jsx("option",{value:u,children:ne[u]},u))})]}),e.jsxs("label",{className:"flex items-center justify-between gap-2",children:["Value",e.jsx("input",{type:"number",value:h,onChange:u=>f(Number(u.target.value)),className:"w-24 rounded border border-border bg-secondary px-1 py-0.5 text-right text-foreground"})]}),e.jsxs("label",{className:"flex items-center justify-between gap-2",children:["Interval",e.jsx("select",{value:j,onChange:u=>S(u.target.value),className:"rounded border border-border bg-secondary px-1 py-0.5 text-foreground",children:ge.map(u=>e.jsx("option",{value:u,children:u},u))})]}),e.jsxs("label",{className:"flex items-center justify-between gap-2",children:["Expiration",e.jsx("input",{type:"datetime-local",value:L,onChange:u=>N(u.target.value),className:"rounded border border-border bg-secondary px-1 py-0.5 text-foreground"})]}),e.jsxs("label",{className:"flex items-center justify-between gap-2",children:["Message",e.jsx("input",{value:T,onChange:u=>k(u.target.value),placeholder:"optional",className:"w-40 rounded border border-border bg-secondary px-1 py-0.5 text-foreground"})]}),e.jsx("p",{className:"text-[10px] text-muted-foreground/70",children:"Open-ended when expiration is empty. Alerts evaluate on closed bars."})]}),e.jsxs("div",{className:"mt-3 flex justify-end gap-2",children:[e.jsx("button",{type:"button",onClick:p,className:"rounded border border-border px-2 py-1 text-[11px]",children:"Cancel"}),e.jsx("button",{type:"button",onClick:c,className:"rounded bg-primary px-2 py-1 text-[11px] font-medium text-primary-foreground",children:r?"Save":"Create"})]})]})}function Xe({instances:s,onUpdate:n,onRemove:a,onClose:p}){return e.jsx(ee,{title:"Indicator object tree",onClose:p,children:e.jsxs("div",{className:"space-y-0.5",children:[s.map(r=>{const l=R(r.type);return l?e.jsxs("div",{className:"flex items-center gap-2 rounded px-1 py-1 text-[11px] hover:bg-secondary",style:{paddingLeft:r.parentUid?20:4},children:[e.jsx("span",{className:"h-2 w-2 rounded-full",style:{backgroundColor:l.color}}),e.jsx("span",{className:"flex-1 truncate",children:l.label}),e.jsx("button",{type:"button",title:"Visibility",onClick:()=>n(r.uid,{visible:r.visible===!1?void 0:!1}),className:"text-muted-foreground hover:text-foreground",children:r.visible===!1?e.jsx(W,{className:"h-3 w-3"}):e.jsx(Q,{className:"h-3 w-3"})}),e.jsx("button",{type:"button",title:"Remove",onClick:()=>a(r.uid),className:"text-muted-foreground hover:text-foreground",children:e.jsx(Z,{className:"h-3 w-3"})})]},r.uid):null}),s.length===0&&e.jsx("p",{className:"text-[11px] text-muted-foreground",children:"No indicators."})]})})}function We({uid:s}){const n=Le(s);if(!n)return null;const a=`${n.kind}: ${n.message}${n.bar===void 0?"":` (bar ${n.bar})`}`;return e.jsx("span",{"data-script-error":s,title:a,className:"rounded bg-red-500/15 px-1 text-[9px] font-medium uppercase text-red-400",children:n.kind})}function ee({title:s,onClose:n,children:a,full:p}){return m.useEffect(()=>{const r=l=>l.key==="Escape"&&n();return window.addEventListener("keydown",r),()=>window.removeEventListener("keydown",r)},[n]),e.jsx("div",{className:"pointer-events-auto fixed inset-0 z-[80] flex items-center justify-center bg-black/50 p-6",children:e.jsxs("div",{className:U("rounded-lg border border-border bg-card p-3 shadow-2xl",p?"flex h-[85vh] w-[min(1100px,92vw)] flex-col overflow-hidden":"max-h-[85vh] w-[340px] overflow-y-auto"),children:[e.jsxs("div",{className:"mb-2 flex items-center justify-between gap-2",children:[e.jsx("h3",{className:"text-xs font-semibold text-foreground",children:s}),e.jsx("button",{type:"button",onClick:n,className:"text-muted-foreground hover:text-foreground",children:e.jsx(Ve,{className:"h-4 w-4"})})]}),a]})})}function et({anchors:s,instances:n,timeframe:a,chartRef:p,onUpdate:r,onRemove:l,onAdd:x,onDuplicate:w,onReorder:h,onOpenSettings:f}){const j=m.useRef(null),S=Ye(s,p,j),[,L]=m.useState(0);m.useEffect(()=>we(()=>L(o=>o+1)),[]);const[N,T]=m.useState({}),[k,c]=m.useState(null),[u,A]=m.useState(null),[V,D]=m.useState(null),[Y,B]=m.useState(!1),J=m.useMemo(()=>{const o=new Map;for(const b of n){const y=ye(n,b);if(b.visible===!1||y.visible===!1||!je(y,a)||!R(b.type))continue;const $=R(y.type),E=($==null?void 0:$.pane)==="overlay"&&!y.pane?be:y.uid,O=o.get(E)??[];O.push(b),o.set(E,O)}return o},[n,a]),H=(o,b)=>r==null?void 0:r(o,b),P=n.find(o=>o.uid===u),_=n.find(o=>o.uid===V),F=o=>{const b=o.intervals,y=o.pinScale??"right";return e.jsxs(e.Fragment,{children:[e.jsx("div",{className:"pointer-events-auto fixed inset-0 z-40",onClick:()=>c(null)}),e.jsxs("div",{className:"pointer-events-auto absolute right-0 top-full z-50 w-52 rounded border border-border bg-card py-1 shadow-xl",children:[e.jsx(v,{icon:e.jsx(De,{className:"h-3 w-3"}),label:"Add alert…",onClick:()=>{D(o.uid),c(null)}}),x&&e.jsx(z,{icon:e.jsx(de,{className:"h-3 w-3"}),label:"Add indicator on indicator",children:He.map(i=>e.jsx(v,{label:i.label,onClick:()=>{x(i.type,o.uid),c(null)}},i.type))}),e.jsxs(z,{icon:e.jsx(Be,{className:"h-3 w-3"}),label:"Visual order",children:[e.jsx(v,{label:"Bring to front",onClick:()=>{h==null||h(o.uid,"front"),c(null)}}),e.jsx(v,{label:"Send to back",onClick:()=>{h==null||h(o.uid,"back"),c(null)}}),e.jsx(v,{label:"Bring forward",onClick:()=>{h==null||h(o.uid,"forward"),c(null)}}),e.jsx(v,{label:"Send backward",onClick:()=>{h==null||h(o.uid,"backward"),c(null)}})]}),e.jsx(z,{icon:e.jsx(Q,{className:"h-3 w-3"}),label:"Visibility on intervals",children:Re.map(i=>e.jsx(v,{label:i.label,checked:((b==null?void 0:b.mode)??"all")===i.mode,onClick:()=>{H(o.uid,{intervals:{mode:i.mode,base:a}}),c(null)}},i.mode))}),e.jsxs(z,{icon:e.jsx(Pe,{className:"h-3 w-3"}),label:"Move to",children:[e.jsx(v,{label:"Panel above",checked:o.pane==="above",onClick:()=>{H(o.uid,{pane:"above"}),c(null)}}),e.jsx(v,{label:"Panel below",checked:o.pane==="below",onClick:()=>{H(o.uid,{pane:"below"}),c(null)}})]}),e.jsx(z,{icon:e.jsx(_e,{className:"h-3 w-3"}),label:`Pin to scale (now ${me[y]})`,children:["right","newRight","newLeft","none"].map(i=>e.jsx(v,{label:me[i],checked:y===i,onClick:()=>{H(o.uid,{pinScale:i}),c(null)}},i))}),e.jsx(v,{icon:e.jsx(Fe,{className:"h-3 w-3"}),label:"Move tables to bottom panel",hint:"This indicator has no data table (yet)",disabled:!0}),e.jsx("div",{className:"my-1 border-t border-border"}),e.jsx(v,{icon:e.jsx(ze,{className:"h-3 w-3"}),label:"Source code…",onClick:()=>{A(o.uid),c(null)}}),e.jsx(v,{icon:e.jsx(Ke,{className:"h-3 w-3"}),label:"Copy",onClick:()=>{w==null||w(o.uid),c(null)}}),e.jsx(v,{icon:e.jsx(W,{className:"h-3 w-3"}),label:"Hide",onClick:()=>{H(o.uid,{visible:!1}),c(null)}}),e.jsx(v,{icon:e.jsx(Z,{className:"h-3 w-3"}),label:"Remove",onClick:()=>{l==null||l(o.uid),c(null)}}),e.jsx(v,{icon:e.jsx(de,{className:"h-3 w-3"}),label:"Object tree",onClick:()=>{B(!0),c(null)}}),e.jsx(v,{icon:e.jsx(ue,{className:"h-3 w-3"}),label:"Settings",onClick:()=>{f==null||f(o.uid),c(null)}})]})]})};return e.jsxs("div",{ref:j,className:"pointer-events-none absolute inset-0 z-10","data-indicator-legends":!0,children:[s.map(o=>{const b=J.get(o.key);if(!b||b.length===0)return null;const y=N[o.key]??!1;return e.jsx("div",{className:"absolute left-3 w-72",style:{top:S[o.key]??0},children:e.jsxs("div",{className:"flex items-start gap-1",children:[e.jsx("button",{type:"button",title:y?"Expand indicators":"Collapse indicators",onClick:()=>T(i=>({...i,[o.key]:!y})),className:"pointer-events-auto mt-0.5 rounded p-0.5 text-muted-foreground hover:bg-secondary hover:text-foreground",children:y?e.jsx(fe,{className:"h-3 w-3"}):e.jsx(Ae,{className:"h-3 w-3"})}),!y&&e.jsx("div",{className:"min-w-0 space-y-0.5",children:b.map(i=>{const $=R(i.type);if(!$)return null;const E=k===i.uid;return e.jsxs("div",{"data-indicator-row":!0,className:"group/row pointer-events-auto relative -ml-1 flex h-5 items-center gap-1 whitespace-nowrap rounded px-1.5 text-[11px] hover:bg-secondary/50",children:[e.jsx("span",{className:"h-1.5 w-1.5 shrink-0 rounded-full",style:{backgroundColor:$.color}}),e.jsx("button",{type:"button",onClick:()=>f==null?void 0:f(i.uid),className:U("max-w-[170px] truncate hover:underline",i.visible===!1?"text-muted-foreground line-through":"text-foreground/90"),children:$.label}),(i.type===xe||i.source)&&e.jsx(We,{uid:i.uid}),e.jsxs("span",{className:"hidden items-center gap-0.5 group-hover/row:flex group-focus-within/row:flex",children:[e.jsx(K,{title:i.visible===!1?"Show":"Hide",onClick:()=>H(i.uid,{visible:i.visible===!1?void 0:!1}),children:i.visible===!1?e.jsx(W,{className:"h-3 w-3"}):e.jsx(Q,{className:"h-3 w-3"})}),e.jsx(K,{title:"Settings",onClick:()=>f==null?void 0:f(i.uid),children:e.jsx(ue,{className:"h-3 w-3"})}),e.jsx(K,{title:"Source code",onClick:()=>A(i.uid),children:e.jsx(Ee,{className:"h-3 w-3"})}),e.jsx(K,{title:"Remove",onClick:()=>l==null?void 0:l(i.uid),children:e.jsx(Z,{className:"h-3 w-3"})}),e.jsx(K,{title:"More",onClick:()=>c(E?null:i.uid),children:e.jsx(Me,{className:"h-3 w-3"})})]}),E&&F(i)]},i.uid)})})]})},o.key)}),P&&e.jsx(Je,{instance:P,onUpdate:o=>r==null?void 0:r(P.uid,o),onClose:()=>A(null)},P.uid),_&&e.jsx(Ge,{instance:_,timeframe:a,onUpdate:o=>r==null?void 0:r(_.uid,o),onClose:()=>D(null)},_.uid),Y&&e.jsx(Xe,{instances:n,onUpdate:(o,b)=>r==null?void 0:r(o,b),onRemove:o=>l==null?void 0:l(o),onClose:()=>B(!1)})]})}function K({title:s,onClick:n,children:a}){return e.jsx("button",{type:"button",title:s,onClick:n,className:"pointer-events-auto rounded p-0.5 text-muted-foreground hover:bg-secondary hover:text-foreground",children:a})}export{Ge as AlertDialog,et as IndicatorLegends,Je as SourceDialog};

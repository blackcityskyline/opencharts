const __vite__mapDeps=(i,m=__vite__mapDeps,d=(m.f||(m.f=["assets/ScriptEditor-CXME0jPz.js","assets/vendor-react-BS8e7wcA.js","assets/index-JLj0G2h6.js","assets/vendor-icons-N3rFpoio.js","assets/index-BZFugFKC.css"])))=>i.map(i=>d[i]);
import{j as je,C as me,k as Ve,l as De,n as _e,v as Oe,o as Q,q as Pe,w as Be,x as Re,y as oe,S as ye,z as Fe,A as xe,D as O,E as U,F as ze,G as Ke,I as Je,J as qe,K as Ge,L as ee,M as X,N as he,P as We,Q as Ye,R as Xe,_ as Qe,U as Ze,V as Ue,W as et}from"./index-JLj0G2h6.js";import{r as d,j as e}from"./vendor-react-BS8e7wcA.js";import{g as we,s as tt,ap as te,a7 as se,ah as fe,aq as st,p as re,E as rt,X as ot,o as nt,r as be,J as lt,ar as it,ae as at,as as ct,al as ut,k as dt}from"./vendor-icons-N3rFpoio.js";function pt(s){return s.params.length===0?"":`  inputs: {
${s.params.map(n=>{const b=!Number.isInteger(n.default)||n.step!==void 0&&n.step<1,o=[];return n.min!==void 0&&o.push(`min: ${n.min}`),n.max!==void 0&&o.push(`max: ${n.max}`),n.step!==void 0&&o.push(`step: ${n.step}`),o.push(`label: ${JSON.stringify(n.label)}`),`    ${n.key}: input.${b?"float":"int"}(${n.default}, { ${o.join(", ")} })`}).join(`,
`)}
  },
`}function S(s,l,n,b){return`indicator({
  id: ${JSON.stringify(s.id)},
  name: ${JSON.stringify(s.label)},
  overlay: ${s.pane==="overlay"},
${pt(s)}  plots: {
${l}
  },
  setup(c) {
${n}
  },
  bar(c, s) {
${b}
  },
});
`}function ve(s){switch(s.id){case"SMA":return S(s,'    sma: { title: "SMA", kind: "line", color: "#f0b90b" }',"    return { sma: c.ta.sma(c.close, c.inputs.period) };",'    c.plot("sma", s.sma.at(0));');case"EMA":return S(s,'    ema: { title: "EMA", kind: "line", color: "#e377c2" }',"    return { ema: c.ta.ema(c.close, c.inputs.period) };",'    c.plot("ema", s.ema.at(0));');case"RSI":return S(s,'    rsi: { title: "RSI", kind: "line", color: "#8884d8" }',"    return { rsi: c.ta.rsi(c.close, c.inputs.period) };",`    c.plot("rsi", s.rsi.at(0));
    c.hline(70, { color: "#555", lineStyle: "dashed" });
    c.hline(30, { color: "#555", lineStyle: "dashed" });`);case"MACD":return S(s,`    macd: { kind: "line", color: "#2196f3" },
    signal: { kind: "line", color: "#ff9800" },
    histogram: { kind: "histogram", color: "#26a69a" }`,`    const fast = c.ta.ema(c.close, c.inputs.fast);
    const slow = c.ta.ema(c.close, c.inputs.slow);
    const line = c.derive(() => fast.at(0) - slow.at(0));
    const signal = c.ta.ema(line, c.inputs.signal);
    const histogram = c.derive(() => line.at(0) - signal.at(0));
    return { line, signal, histogram };`,`    c.plot("macd", s.line.at(0));
    c.plot("signal", s.signal.at(0));
    const v = s.histogram.at(0);
    c.plot("histogram", v, { color: v >= 0 ? "#26a69a99" : "#ef535099" });`);case"BOLL":return S(s,`    upper: { kind: "line", color: "#26a69a80" },
    middle: { kind: "line", color: "#26a69a" },
    lower: { kind: "line", color: "#26a69a80" }`,`    const middle = c.ta.sma(c.close, c.inputs.period);
    const deviation = c.ta.stdev(c.close, c.inputs.period);
    return { middle, deviation };`,`    const middle = s.middle.at(0);
    const offset = s.deviation.at(0) * c.inputs.stdDev;
    c.plot("middle", middle);
    c.plot("upper", middle + offset);
    c.plot("lower", middle - offset);`);case"ATR":return S(s,'    atr: { kind: "line", color: "#ff7043" }',"    return { atr: c.ta.atr(c.high, c.low, c.close, c.inputs.period) };",'    c.plot("atr", s.atr.at(0));');case"STOCH":return S(s,`    k: { kind: "line", color: "#ab47bc" },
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
    c.plot("d", s.d.at(0));`);case"VWAP":return S(s,'    vwap: { kind: "line", color: "#42a5f5", width: 2, lineStyle: "dashed" }',"    return { priceVolume: c.var(0), volume: c.var(0) };",`    const typical = (c.high.at(0) + c.low.at(0) + c.close.at(0)) / 3;
    const volume = Number.isFinite(c.volume.at(0)) && c.volume.at(0) > 0 ? c.volume.at(0) : 0;
    s.priceVolume.value += typical * volume;
    s.volume.value += volume;
    c.plot("vwap", s.volume.value > 0 ? s.priceVolume.value / s.volume.value : typical);`);case"VOL":return S(s,`    up: { kind: "histogram", color: "#26a69a99" },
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
    }`);case"TT_EMA":return S(s,`    ema1: { kind: "line", color: "#48464664" },
    ema2: { kind: "line", color: "#2195f323" },
    ema3: { kind: "line", color: "#48ac4b1a" }`,`    return {
      ema1: c.ta.ema(c.ohlc4, c.inputs.length1),
      ema2: c.ta.ema(c.ohlc4, c.inputs.length2),
      ema3: c.ta.ema(c.ohlc4, c.inputs.length3),
    };`,`    if (c.inputs.show1) c.plot("ema1", s.ema1.at(0));
    if (c.inputs.show2) c.plot("ema2", s.ema2.at(0));
    if (c.inputs.show3) c.plot("ema3", s.ema3.at(0));`);case"TT_KC":return S(s,`    upper: { kind: "line", color: "#2962ff" },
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
    c.plot("lower", basis - range * mult);`);case"TT_FRACTALS":return S(s,"",`    const promoted = (entries) => {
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
    }`);case"TT_310":return S(s,`    histogram: { kind: "histogram", color: "#2e7d32" },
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
    c.hline(0, { color: "#888", lineStyle: "solid" });`);case"TT_RSI_DIV":return S(s,`    rsi: { kind: "line", color: "#7e57c2" },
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
    }`);case"SDK_SCRIPT":return S(s,'    sma: { kind: "line", color: "#8b5cf6" }',"    return { sma: c.ta.sma(c.close, 20) };",'    c.plot("sma", s.sma.at(0));');default:return S(s,'    line: { kind: "line" }',"    return { line: c.ta.sma(c.close, 20) };",'    c.plot("line", s.line.at(0));')}}const mt=d.lazy(()=>Qe(()=>import("./ScriptEditor-CXME0jPz.js"),__vite__mapDeps([0,1,2,3,4])).then(s=>({default:s.ScriptEditor}))),ke="__price",xt=[{mode:"currentAndAbove",label:"Current interval and above"},{mode:"currentAndBelow",label:"Current and below"},{mode:"currentOnly",label:"Current only"},{mode:"all",label:"All intervals"}],ge={right:"right scale",newRight:"new right scale",newLeft:"new left scale",none:"no scale"};function ht(s,l,n){const[b,o]=d.useState({});return d.useLayoutEffect(()=>{const x=l.current,h=n.current;if(!x||!h)return;const a=()=>{var V,C;const H=h.getBoundingClientRect(),p=(V=h.parentElement)==null?void 0:V.querySelector("[data-chart-legend-header]"),g={[ke]:p?p.getBoundingClientRect().bottom-H.top+4:42},T=x.panes(),E=[];let w=0;for(let u=0;u<T.length;u++)E[u]=w,w+=((C=T[u])==null?void 0:C.getHeight())??0;for(const u of s)u.placement!=="overlay"&&(g[u.key]=(E[u.pane.paneIndex()]??0)+4);o(g)};a();const L=new ResizeObserver(a);L.observe(h);for(const H of s){const p=H.pane.getHTMLElement();p&&L.observe(p)}return window.addEventListener("resize",a),()=>{L.disconnect(),window.removeEventListener("resize",a)}},[s,l,n]),b}function y({icon:s,label:l,hint:n,onClick:b,checked:o,disabled:x}){return e.jsxs("button",{type:"button",disabled:x,title:n,onClick:b,className:oe("flex w-full items-center gap-2 px-2 py-1 text-left text-[11px] hover:bg-secondary",x?"cursor-default text-muted-foreground/50":"text-foreground"),children:[e.jsx("span",{className:"flex icon-sm items-center justify-center opacity-70",children:s??(o?"✓":null)}),e.jsx("span",{className:"flex-1 truncate",children:l})]})}function W({label:s,icon:l,children:n}){return e.jsxs("div",{className:"group/sub relative",children:[e.jsxs("button",{type:"button",className:"flex w-full items-center gap-2 px-2 py-1 text-left text-[11px] text-foreground hover:bg-secondary",children:[e.jsx("span",{className:"flex icon-sm items-center justify-center opacity-70",children:l}),e.jsx("span",{className:"flex-1 truncate",children:s}),e.jsx(we,{className:"icon-xs opacity-60"})]}),e.jsx("div",{className:"invisible absolute left-full top-0 z-50 min-w-48 rounded-control border border-outline bg-card py-1 shadow-xl group-focus-within/sub:visible group-hover/sub:visible",children:n})]})}function ft({instance:s,candles:l,replayCandles:n,onUpdate:b,onClose:o}){var ue,de,pe;const x=je(s.type),h=s.type===ye,[a]=d.useState(h?s.uid:x?Fe(x.id):s.uid),[L,H]=d.useState(()=>{var i;const t=(i=xe().find(m=>m.id===a))==null?void 0:i.source;return t!==void 0?t:s.source!==void 0?s.source:h?"":x?ve(x):""}),p=d.useRef(L);d.useEffect(()=>{p.current=L},[L]);const[g,T]=d.useState(""),[E,w]=d.useState(null),[V,C]=d.useState(null),[u,P]=d.useState(null),[v,D]=d.useState(!1),[$,z]=d.useState(null),[q,K]=d.useState(null),[I,J]=d.useState(()=>O(a)),[B,R]=d.useState(()=>U(a)),[F,Z]=d.useState(null),[r,f]=d.useState(null);if(!x)return null;const j=t=>{const i=/\boverlay\s*:\s*(true|false)\b/.exec(t);return i?i[1]==="false"?"below":void 0:null},c=()=>{J(O(a)),R(U(a))},k=()=>{var M;const t=((M=O(a).at(-1))==null?void 0:M.number)??0,i=p.current;ee({id:a,name:X(i,x.label),source:i,message:g.trim()||void 0});const m=O(a),N=m.at(-1);J(m),R(U(a)),T(""),w(null),D(!0),C(N&&N.number>t?`Saved version #${N.number} as a draft. Apply it to run it on the chart.`:"No changes to save.")},A=()=>{const t=p.current;let i=O(a).at(-1);if((!i||i.source!==t)&&(ee({id:a,name:X(t,x.label),source:t,message:g.trim()||void 0}),T(""),i=O(a).at(-1)),!i)return;he(a,i.number),c();const m=j(i.source);b(m===null?{source:i.source}:{source:i.source,pane:m}),w(null),D(!1),C(`Applied version #${i.number}.`)},G=(t,i)=>{D(!1),w(null),P(null),C("Running…"),et(p.current,t,s.params).then(m=>{const N=m.ok?null:m.error??{kind:"runtime",message:"failed"};w(N),P(m.logs??[]);const M=t.length;C(N?null:i?`Ran replay on ${M} bars, ${Object.keys(m.plots).length} plot(s).`:`Ran on ${M} bars, ${Object.keys(m.plots).length} plot(s).`)})},Ne=()=>{const i=xe().find(Me=>Me.id===a)??{id:a,name:X(p.current,x.label),source:p.current,versions:[{number:1,source:p.current,author:"owner",at:Date.now(),parent:null}]},m=We(i),N=new Blob([m],{type:"application/json"}),M=document.createElement("a"),_=typeof URL.createObjectURL=="function"?URL.createObjectURL(N):`data:application/json;charset=utf-8,${encodeURIComponent(m)}`;M.href=_,M.download=`${i.name.replace(/[^A-Za-z0-9._-]+/g,"-")||"script"}.opencharts-script.json`,M.click(),_.startsWith("blob:")&&URL.revokeObjectURL(_)},Se=async t=>{let i;try{i=typeof t.text=="function"?await t.text():await new Promise((N,M)=>{const _=new FileReader;_.onload=()=>N(String(_.result??"")),_.onerror=()=>M(_.error),_.readAsText(t)})}catch{K("could not read the selected script file"),z(null);return}const m=Ye(i);if(!m.ok){K(m.error),z(null);return}K(null),z(m.script)},Ce=()=>{if(!$)return;const i=Xe({...$,id:a}).find(m=>m.id===a)??$;p.current=i.source,H(i.source),J(O(a)),R(null),z(null),K(null),w(null),D(!1),C("Imported as a draft authored import. Apply it to run it on the chart.")},Le=()=>G(l??Ge(s.uid),!1),He=()=>G(n??[],!0),Ie=t=>t.at>0?new Date(t.at).toLocaleString():"unknown time",Te=t=>{var N;const i=((N=O(a).at(-1))==null?void 0:N.number)??0,m=Ze(a,t.number);p.current=t.source,H(t.source),w(null),P(null),D(!1),c(),C(m&&m.number>i?`Restored version #${t.number} as version #${m.number}. Apply it to run it.`:`Version #${t.number} is already the latest draft.`)},Ee=(t,i)=>{Ue(a,t,i),J(O(a))},$e=()=>{const t=h?"":ve(x);p.current=t,H(t),b({source:void 0,pane:void 0}),ee({id:a,name:X(t,x.label),source:t}),he(a,null),c(),w(null),P(null),C(h?"Cleared the script.":"Restored the built-in source."),D(!1)},le=F!==null&&I.some(t=>t.number===F)?F:(ue=I[0])==null?void 0:ue.number,ie=r!==null&&I.some(t=>t.number===r)?r:(de=I.at(-1))==null?void 0:de.number,ae=I.find(t=>t.number===le),ce=I.find(t=>t.number===ie),Ae=ae&&ce?ze(ae.source,ce.source):[];return e.jsx(ne,{title:`${x.label} source`,onClose:o,full:!0,children:e.jsxs("div",{className:"flex min-h-0 flex-1 flex-col gap-2",children:[e.jsxs("div",{className:"flex flex-wrap items-center gap-2",children:[e.jsx("button",{type:"button",onClick:Le,className:"rounded-control border border-outline px-2 py-1 text-[11px]",children:"Run"}),n!==void 0&&e.jsx("button",{type:"button",onClick:He,className:"rounded-control border border-outline px-2 py-1 text-[11px]",children:"Run replay"}),e.jsx("button",{type:"button",onClick:k,className:"rounded-control border border-outline px-2 py-1 text-[11px]",children:"Save"}),e.jsx("button",{type:"button",onClick:A,className:"rounded-control bg-primary px-2 py-1 text-[11px] font-medium text-primary-foreground",children:"Apply"}),e.jsx("button",{type:"button",onClick:$e,className:"rounded-control border border-outline px-2 py-1 text-[11px]",children:"Reset"}),e.jsx("button",{type:"button",onClick:()=>navigator.clipboard.writeText(p.current),className:"rounded-control border border-outline px-2 py-1 text-[11px]",children:"Copy"}),e.jsx("button",{type:"button","data-export-script":!0,onClick:Ne,className:"rounded-control border border-outline px-2 py-1 text-[11px]",children:"Export"}),e.jsxs("label",{className:"cursor-pointer rounded-control border border-outline px-2 py-1 text-[11px]",children:["Import",e.jsx("input",{type:"file","aria-label":"Import script file",accept:".json,.opencharts-script,application/json",className:"hidden",onChange:t=>{var N;const i=t.currentTarget,m=(N=i.files)==null?void 0:N[0];m&&Se(m).finally(()=>{i.value=""})}})]}),e.jsx("input",{"aria-label":"Version message",value:g,onChange:t=>T(t.target.value),placeholder:"Version message",className:"w-40 rounded-control border border-outline bg-secondary px-1.5 py-1 text-[11px] text-foreground"}),e.jsx("span",{className:"text-[11px] text-muted-foreground",children:v?"Saved.":"Tab inserts spaces, Ctrl/Cmd+S saves, Esc closes."})]}),q&&e.jsx("p",{"data-script-import-error":!0,className:"rounded-control border border-outline bg-red-500/10 px-2 py-1 text-[11px] text-red-300",children:q}),$&&e.jsxs("section",{"data-script-import-preview":!0,className:"shrink-0 rounded-control border border-outline bg-background p-2",children:[e.jsxs("div",{className:"flex items-center gap-2",children:[e.jsxs("span",{className:"text-[11px] font-medium text-foreground",children:["Import ",$.name," (",((pe=$.versions)==null?void 0:pe.length)??0," versions)"]}),e.jsx("button",{type:"button",onClick:Ce,className:"rounded-control bg-primary px-2 py-1 text-[11px] font-medium text-primary-foreground",children:"Save imported draft"}),e.jsx("button",{type:"button",onClick:()=>{z(null),K(null)},className:"rounded-control border border-outline px-2 py-1 text-[11px]",children:"Cancel"})]}),e.jsx("pre",{"data-import-source":!0,className:"mt-1 max-h-32 overflow-auto whitespace-pre-wrap font-mono text-[10px] text-muted-foreground",children:$.source})]}),e.jsxs("div",{className:"flex min-h-0 flex-1 gap-2",children:[e.jsxs("div",{className:"flex min-h-0 flex-1 flex-col gap-1",children:[e.jsx("div",{"data-source-editor":!0,className:"flex min-h-0 flex-1 overflow-hidden rounded-control border border-outline bg-background",children:e.jsx(d.Suspense,{fallback:e.jsx("div",{className:"p-2 text-[11px] text-muted-foreground",children:"Loading editor…"}),children:e.jsx(mt,{value:L,onChange:t=>{p.current=t,H(t),D(!1),C(null),w(null)},onSave:k,error:E})})}),e.jsxs("p",{className:"text-[11px] text-muted-foreground",children:["SDK script"," ",e.jsx("code",{children:"indicator({ ... })"}),". Runs only in the sandbox;"," ",e.jsx("code",{children:"c.ta"}),", ",e.jsx("code",{children:"c.plot"}),", ",e.jsx("code",{children:"c.mark"})," and"," ",e.jsx("code",{children:"input.*"})," are in scope."]}),E&&E.line===void 0&&e.jsx("p",{"data-source-error":!0,className:"whitespace-pre-wrap rounded-control border border-outline bg-red-500/10 px-2 py-1 font-mono text-[11px] text-red-300",children:`${E.message}${E.bar===void 0?"":` (bar ${E.bar})`}`}),V&&e.jsx("p",{"data-source-notice":!0,className:"text-[11px] text-muted-foreground",children:V}),u!==null&&e.jsx("section",{"data-source-output":!0,"aria-label":"Script output",className:"max-h-28 shrink-0 overflow-auto rounded-control border border-outline bg-background px-2 py-1 font-mono text-[11px] text-muted-foreground",children:u.length===0?e.jsx("p",{children:"No console output."}):u.map((t,i)=>e.jsx("div",{children:t},i))})]}),e.jsxs("aside",{className:"flex w-60 shrink-0 flex-col overflow-hidden rounded-control border border-outline",children:[e.jsx("div",{className:"border-b border-outline px-2 py-1 text-[10px] font-semibold uppercase tracking-wider text-muted-foreground",children:"Versions"}),e.jsxs("div",{className:"min-h-0 flex-1 space-y-0.5 overflow-y-auto p-1",children:[I.length===0&&e.jsx("p",{className:"px-1 py-2 text-[11px] text-muted-foreground",children:"Every save keeps a version."}),[...I].reverse().map(t=>e.jsxs("div",{"data-script-version":t.number,className:"rounded-control px-1.5 py-1 text-[11px] text-muted-foreground hover:bg-secondary",children:[e.jsxs("div",{className:"flex items-center gap-1",children:[e.jsxs("button",{type:"button","data-restore-version":t.number,title:`Restore version ${t.number}`,onClick:()=>Te(t),className:"min-w-0 flex-1 truncate text-left hover:text-foreground",children:["#",t.number," · ",t.author," · ",Ie(t)]}),B===t.number&&e.jsx("span",{"data-applied-version":t.number,className:"rounded-control bg-emerald-500/15 px-1 text-[9px] font-medium uppercase text-emerald-400",children:"applied"})]}),t.label&&e.jsx("div",{"data-version-label":!0,className:"truncate text-[10px] text-primary",children:t.label}),t.message&&e.jsx("div",{"data-script-message":!0,className:"truncate text-[10px] text-foreground/70",children:t.message}),e.jsx("input",{"aria-label":`Tag version ${t.number}`,value:t.label??"",onChange:i=>Ee(t.number,i.target.value),placeholder:"tag",className:"mt-0.5 w-full rounded-control border border-outline bg-transparent px-1 py-0.5 text-[10px] text-foreground"})]},t.number))]})]})]}),I.length>0&&e.jsxs("section",{"data-script-diff":!0,className:"flex max-h-48 min-h-0 shrink-0 flex-col overflow-hidden rounded-control border border-outline",children:[e.jsxs("div",{className:"flex items-center gap-2 border-b border-outline px-2 py-1 text-[10px] text-muted-foreground",children:[e.jsx("span",{className:"font-semibold uppercase tracking-wider",children:"Diff"}),e.jsx("select",{"aria-label":"Diff base version",value:le??"",onChange:t=>Z(Number(t.target.value)),className:"rounded-control border border-outline bg-secondary px-1 py-0.5 text-[10px] text-foreground",children:I.map(t=>e.jsxs("option",{value:t.number,children:["#",t.number]},t.number))}),e.jsx("span",{children:"vs"}),e.jsx("select",{"aria-label":"Diff against version",value:ie??"",onChange:t=>f(Number(t.target.value)),className:"rounded-control border border-outline bg-secondary px-1 py-0.5 text-[10px] text-foreground",children:I.map(t=>e.jsxs("option",{value:t.number,children:["#",t.number]},t.number))})]}),e.jsx("div",{className:"min-h-0 flex-1 overflow-auto py-1 font-mono text-[11px] leading-5",children:Ae.map((t,i)=>e.jsxs("div",{"data-diff-line":t.kind,"data-diff-added":t.kind==="added"?"":void 0,"data-diff-removed":t.kind==="removed"?"":void 0,className:t.kind==="added"?"bg-emerald-500/10 px-2 text-emerald-300":t.kind==="removed"?"bg-red-500/10 px-2 text-red-300":"px-2 text-muted-foreground",children:[t.kind==="added"?"+ ":t.kind==="removed"?"- ":"  ",t.text]},i))})]})]})})}function bt(s){if(s==null)return"";const l=new Date(s),n=b=>String(b).padStart(2,"0");return`${l.getFullYear()}-${n(l.getMonth()+1)}-${n(l.getDate())}T${n(l.getHours())}:${n(l.getMinutes())}`}function vt({instance:s,timeframe:l,onUpdate:n,onClose:b,alert:o}){const x=je(s.type),[h,a]=d.useState((o==null?void 0:o.condition)??"crossingUp"),[L,H]=d.useState((o==null?void 0:o.value)??0),[p,g]=d.useState((o==null?void 0:o.interval)??l),[T,E]=d.useState(bt(o==null?void 0:o.expiration)),[w,V]=d.useState((o==null?void 0:o.message)??"");if(!x)return null;const C=()=>{const u={id:(o==null?void 0:o.id)??Ke(),condition:h,value:L,interval:p,expiration:T?new Date(T).getTime():null,message:w,createdAt:(o==null?void 0:o.createdAt)??Date.now()},P=(s.alerts??[]).filter(v=>v.id!==u.id);n({alerts:[...P,u]}),b()};return e.jsxs(ne,{title:`Add alert — ${x.label}`,onClose:b,children:[e.jsxs("div",{className:"space-y-2 text-[11px] text-muted-foreground",children:[e.jsxs("label",{className:"flex items-center justify-between gap-2",children:["Condition",e.jsx("select",{value:h,onChange:u=>a(u.target.value),className:"rounded-control border border-outline bg-secondary px-1 py-0.5 text-foreground",children:Object.keys(me).map(u=>e.jsx("option",{value:u,children:me[u]},u))})]}),e.jsxs("label",{className:"flex items-center justify-between gap-2",children:["Value",e.jsx("input",{type:"number",value:L,onChange:u=>H(Number(u.target.value)),className:"w-24 rounded-control border border-outline bg-secondary px-1 py-0.5 text-right text-foreground"})]}),e.jsxs("label",{className:"flex items-center justify-between gap-2",children:["Interval",e.jsx("select",{value:p,onChange:u=>g(u.target.value),className:"rounded-control border border-outline bg-secondary px-1 py-0.5 text-foreground",children:Ve.map(u=>e.jsx("option",{value:u,children:u},u))})]}),e.jsxs("label",{className:"flex items-center justify-between gap-2",children:["Expiration",e.jsx("input",{type:"datetime-local",value:T,onChange:u=>E(u.target.value),className:"rounded-control border border-outline bg-secondary px-1 py-0.5 text-foreground"})]}),e.jsxs("label",{className:"flex items-center justify-between gap-2",children:["Message",e.jsx("input",{value:w,onChange:u=>V(u.target.value),placeholder:"optional",className:"w-40 rounded-control border border-outline bg-secondary px-1 py-0.5 text-foreground"})]}),e.jsx("p",{className:"text-[10px] text-muted-foreground/70",children:"Open-ended when expiration is empty. Alerts evaluate on closed bars."})]}),e.jsxs("div",{className:"mt-3 flex justify-end gap-2",children:[e.jsx("button",{type:"button",onClick:b,className:"rounded-control border border-outline px-2 py-1 text-[11px]",children:"Cancel"}),e.jsx("button",{type:"button",onClick:C,className:"rounded-control bg-primary px-2 py-1 text-[11px] font-medium text-primary-foreground",children:o?"Save":"Create"})]})]})}function gt({instances:s,onUpdate:l,onRemove:n,onClose:b}){return e.jsx(ne,{title:"Indicator object tree",onClose:b,children:e.jsxs("div",{className:"space-y-0.5",children:[s.map(o=>{const x=Q(o.type);return x?e.jsxs("div",{className:"flex items-center gap-2 rounded-control px-1 py-1 text-[11px] hover:bg-secondary",style:{paddingLeft:o.parentUid?20:4},children:[e.jsx("span",{className:"h-2 w-2 rounded-pill",style:{backgroundColor:x.color}}),e.jsx("span",{className:"flex-1 truncate",children:x.label}),e.jsx("button",{type:"button",title:"Visibility",onClick:()=>l(o.uid,{visible:o.visible===!1?void 0:!1}),className:"text-muted-foreground hover:text-foreground",children:o.visible===!1?e.jsx(te,{className:"icon-xs"}):e.jsx(se,{className:"icon-xs"})}),e.jsx("button",{type:"button",title:"Remove",onClick:()=>n(o.uid),className:"text-muted-foreground hover:text-foreground",children:e.jsx(re,{className:"icon-xs"})})]},o.uid):null}),s.length===0&&e.jsx("p",{className:"text-[11px] text-muted-foreground",children:"No indicators."})]})})}function jt({uid:s}){const l=Je(s);if(!l)return null;const n=`${l.kind}: ${l.message}${l.bar===void 0?"":` (bar ${l.bar})`}`;return e.jsx("span",{"data-script-error":s,title:n,className:"rounded-control bg-red-500/15 px-1 text-[9px] font-medium uppercase text-red-400",children:l.kind})}function ne({title:s,onClose:l,children:n,full:b}){return d.useEffect(()=>{const o=x=>x.key==="Escape"&&l();return window.addEventListener("keydown",o),()=>window.removeEventListener("keydown",o)},[l]),e.jsx("div",{className:"pointer-events-auto fixed inset-0 z-[80] flex items-center justify-center bg-black/50 p-6",children:e.jsxs("div",{className:oe("rounded-panel border border-outline bg-card p-3 shadow-2xl",b?"flex h-[85vh] w-[min(1100px,92vw)] flex-col overflow-hidden":"max-h-[85vh] w-[340px] overflow-y-auto"),children:[e.jsxs("div",{className:"mb-2 flex items-center justify-between gap-2",children:[e.jsx("h3",{className:"text-xs font-semibold text-foreground",children:s}),e.jsx("button",{type:"button",onClick:l,className:"text-muted-foreground hover:text-foreground",children:e.jsx(ot,{className:"icon-md"})})]}),n]})})}function Nt({anchors:s,instances:l,timeframe:n,chartRef:b,candles:o,replayCandles:x,onUpdate:h,onRemove:a,onAdd:L,onDuplicate:H,onReorder:p,onOpenSettings:g}){const T=d.useRef(null),E=ht(s,b,T),[w,V]=d.useState(0);d.useEffect(()=>De(()=>V(r=>r+1)),[]);const[C,u]=d.useState({}),[P,v]=d.useState(null),[D,$]=d.useState(null),[z,q]=d.useState(null),[K,I]=d.useState(!1),J=d.useMemo(()=>{const r=new Map;for(const f of l){const j=_e(l,f);if(f.visible===!1||j.visible===!1||!Oe(j,n)||!Q(f.type))continue;const k=Q(j.type),A=(k==null?void 0:k.pane)==="overlay"&&!j.pane?ke:j.uid,G=r.get(A)??[];G.push(f),r.set(A,G)}return r},[l,n]),B=(r,f)=>h==null?void 0:h(r,f),R=l.find(r=>r.uid===D),F=l.find(r=>r.uid===z);d.useEffect(()=>{if(h)for(const r of l){if(!Pe(r))continue;const f={},j=Be(r.uid);if(j&&r.style){const k=Object.fromEntries(Object.entries(r.style).filter(([A])=>j.has(A)));Object.keys(k).length!==Object.keys(r.style).length&&(f.style=k)}const c=Re(r.uid);if(c&&r.objects){const k=Object.fromEntries(Object.entries(r.objects).filter(([A])=>c.has(A)));Object.keys(k).length!==Object.keys(r.objects).length&&(f.objects=k)}(f.style!==void 0||f.objects!==void 0)&&h(r.uid,f)}},[l,w,h]);const Z=r=>{const f=r.intervals,j=r.pinScale??"right";return e.jsxs(e.Fragment,{children:[e.jsx("div",{className:"pointer-events-auto fixed inset-0 z-40",onClick:()=>v(null)}),e.jsxs("div",{className:"pointer-events-auto absolute right-0 top-full z-50 w-52 rounded-control border border-outline bg-card py-1 shadow-xl",children:[e.jsx(y,{icon:e.jsx(nt,{className:"icon-xs"}),label:"Add alert…",onClick:()=>{q(r.uid),v(null)}}),L&&e.jsx(W,{icon:e.jsx(be,{className:"icon-xs"}),label:"Add indicator on indicator",children:qe.map(c=>e.jsx(y,{label:c.label,onClick:()=>{L(c.type,r.uid),v(null)}},c.type))}),e.jsxs(W,{icon:e.jsx(lt,{className:"icon-xs"}),label:"Visual order",children:[e.jsx(y,{label:"Bring to front",onClick:()=>{p==null||p(r.uid,"front"),v(null)}}),e.jsx(y,{label:"Send to back",onClick:()=>{p==null||p(r.uid,"back"),v(null)}}),e.jsx(y,{label:"Bring forward",onClick:()=>{p==null||p(r.uid,"forward"),v(null)}}),e.jsx(y,{label:"Send backward",onClick:()=>{p==null||p(r.uid,"backward"),v(null)}})]}),e.jsx(W,{icon:e.jsx(se,{className:"icon-xs"}),label:"Visibility on intervals",children:xt.map(c=>e.jsx(y,{label:c.label,checked:((f==null?void 0:f.mode)??"all")===c.mode,onClick:()=>{B(r.uid,{intervals:{mode:c.mode,base:n}}),v(null)}},c.mode))}),e.jsxs(W,{icon:e.jsx(it,{className:"icon-xs"}),label:"Move to",children:[e.jsx(y,{label:"Panel above",checked:r.pane==="above",onClick:()=>{B(r.uid,{pane:"above"}),v(null)}}),e.jsx(y,{label:"Panel below",checked:r.pane==="below",onClick:()=>{B(r.uid,{pane:"below"}),v(null)}})]}),e.jsx(W,{icon:e.jsx(at,{className:"icon-xs"}),label:`Pin to scale (now ${ge[j]})`,children:["right","newRight","newLeft","none"].map(c=>e.jsx(y,{label:ge[c],checked:j===c,onClick:()=>{B(r.uid,{pinScale:c}),v(null)}},c))}),e.jsx(y,{icon:e.jsx(ct,{className:"icon-xs"}),label:"Move tables to bottom panel",hint:"This indicator has no data table (yet)",disabled:!0}),e.jsx("div",{className:"my-1 border-t border-outline"}),e.jsx(y,{icon:e.jsx(ut,{className:"icon-xs"}),label:"Source code…",onClick:()=>{$(r.uid),v(null)}}),e.jsx(y,{icon:e.jsx(dt,{className:"icon-xs"}),label:"Copy",onClick:()=>{H==null||H(r.uid),v(null)}}),e.jsx(y,{icon:e.jsx(te,{className:"icon-xs"}),label:"Hide",onClick:()=>{B(r.uid,{visible:!1}),v(null)}}),e.jsx(y,{icon:e.jsx(re,{className:"icon-xs"}),label:"Remove",onClick:()=>{a==null||a(r.uid),v(null)}}),e.jsx(y,{icon:e.jsx(be,{className:"icon-xs"}),label:"Object tree",onClick:()=>{I(!0),v(null)}}),e.jsx(y,{icon:e.jsx(fe,{className:"icon-xs"}),label:"Settings",onClick:()=>{g==null||g(r.uid),v(null)}})]})]})};return e.jsxs("div",{ref:T,className:"pointer-events-none absolute inset-0 z-10","data-indicator-legends":!0,children:[s.map(r=>{const f=J.get(r.key);if(!f||f.length===0)return null;const j=C[r.key]??!1;return e.jsx("div",{className:"absolute left-3 w-72",style:{top:E[r.key]??0},children:e.jsxs("div",{className:"flex items-start gap-1",children:[e.jsx("button",{type:"button",title:j?"Expand indicators":"Collapse indicators",onClick:()=>u(c=>({...c,[r.key]:!j})),className:"pointer-events-auto mt-0.5 rounded-control p-0.5 text-muted-foreground hover:bg-secondary hover:text-foreground",children:j?e.jsx(we,{className:"icon-xs"}):e.jsx(tt,{className:"icon-xs"})}),!j&&e.jsx("div",{className:"min-w-0 space-y-0.5",children:f.map(c=>{const k=Q(c.type);if(!k)return null;const A=P===c.uid;return e.jsxs("div",{"data-indicator-row":!0,className:"group/row pointer-events-auto relative -ml-1 flex h-5 items-center gap-1 whitespace-nowrap rounded-control px-1.5 text-[11px] hover:bg-secondary/50",children:[e.jsx("span",{className:"h-1.5 w-1.5 shrink-0 rounded-pill",style:{backgroundColor:k.color}}),e.jsx("button",{type:"button",onClick:()=>g==null?void 0:g(c.uid),className:oe("max-w-[170px] truncate hover:underline",c.visible===!1?"text-muted-foreground line-through":"text-foreground/90"),children:k.label}),(c.type===ye||c.source)&&e.jsx(jt,{uid:c.uid}),e.jsxs("span",{className:"hidden items-center gap-0.5 group-hover/row:flex group-focus-within/row:flex",children:[e.jsx(Y,{title:c.visible===!1?"Show":"Hide",onClick:()=>B(c.uid,{visible:c.visible===!1?void 0:!1}),children:c.visible===!1?e.jsx(te,{className:"icon-xs"}):e.jsx(se,{className:"icon-xs"})}),e.jsx(Y,{title:"Settings",onClick:()=>g==null?void 0:g(c.uid),children:e.jsx(fe,{className:"icon-xs"})}),e.jsx(Y,{title:"Source code",onClick:()=>$(c.uid),children:e.jsx(st,{className:"icon-xs"})}),e.jsx(Y,{title:"Remove",onClick:()=>a==null?void 0:a(c.uid),children:e.jsx(re,{className:"icon-xs"})}),e.jsx(Y,{title:"More",onClick:()=>v(A?null:c.uid),children:e.jsx(rt,{className:"icon-xs"})})]}),A&&Z(c)]},c.uid)})})]})},r.key)}),R&&e.jsx(ft,{instance:R,candles:o,replayCandles:x,onUpdate:r=>h==null?void 0:h(R.uid,r),onClose:()=>$(null)},R.uid),F&&e.jsx(vt,{instance:F,timeframe:n,onUpdate:r=>h==null?void 0:h(F.uid,r),onClose:()=>q(null)},F.uid),K&&e.jsx(gt,{instances:l,onUpdate:(r,f)=>h==null?void 0:h(r,f),onRemove:r=>a==null?void 0:a(r),onClose:()=>I(!1)})]})}function Y({title:s,onClick:l,children:n}){return e.jsx("button",{type:"button",title:s,onClick:l,className:"pointer-events-auto rounded-control p-0.5 text-muted-foreground hover:bg-secondary hover:text-foreground",children:n})}export{vt as AlertDialog,Nt as IndicatorLegends,ft as SourceDialog};

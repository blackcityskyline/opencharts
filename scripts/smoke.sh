#!/usr/bin/env bash
# Post-deploy smoke test for the self-hosted terminal (docs/ROADMAP.md → 25.10).
# One line per check, non-zero exit if any fails. Run it after every deploy:
#
#   scripts/smoke.sh https://$OCD_HOST:3443 "$OCD_PASSWORD"
#   scripts/smoke.sh https://$OCD_HOST:3443          # open network, no password
#
#   SMOKE_INSECURE=1     accept the self-signed certificate (the LAN default)
#   SMOKE_SKIP_LOCKOUT=1 skip the five-failure check when re-running inside the
#                        60 s window it leaves behind on this IP
#   SMOKE_USER=<name>    log in as that user instead of the owner (deploy.sh
#                        uses a temporary user and removes it afterwards)
set -uo pipefail

BASE=${1:-}
# 30.13: a client inside OCD_OPEN_NETS is authenticated by its address, so the
# password is only needed from outside it. Whether this client is inside is
# answered by `/api/me` below, not guessed here.
PASSWORD=${2:-}
if [[ -z $BASE ]]; then
  echo "usage: scripts/smoke.sh <base-url> [password]" >&2
  exit 2
fi
BASE=${BASE%/}
for tool in curl node; do
  command -v "$tool" >/dev/null || { echo "smoke: $tool is required" >&2; exit 2; }
done
NODE_VERSION=$(node --version 2>/dev/null || true)
NODE_MAJOR=${NODE_VERSION#v}
NODE_MAJOR=${NODE_MAJOR%%.*}
if [[ ! $NODE_MAJOR =~ ^[0-9]+$ ]] || (( NODE_MAJOR < 22 )); then
  echo "smoke: node 22 or newer is required (running ${NODE_VERSION:-unknown})" >&2
  exit 2
fi

INSECURE=${SMOKE_INSECURE:-0}
CURL=(curl -sS --max-time 20)
[[ $INSECURE == 1 ]] && CURL+=(-k)

TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT
JAR=$TMP/cookies
FAILED=0

ok() { printf 'ok    %s\n' "$*"; }
fail() { printf 'FAIL  %s\n' "$*"; FAILED=1; }
skip() { printf 'skip  %s\n' "$*"; }

# 0. Plain HTTP on the TLS port redirects instead of answering 400 (27.2).
PLAIN=${BASE/https:/http:}
plain_head=$("${CURL[@]}" -I "$PLAIN/" 2>&1)
plain_code=$(printf '%s\n' "$plain_head" | head -1 | awk '{ print $2 }')
plain_location=$(printf '%s\n' "$plain_head" | tr -d '\r' | awk 'tolower($1) == "location:" { print $2 }')
if [[ $plain_code == 301 && $plain_location == https://* ]]; then
  ok "plain http ${PLAIN}/ -> $plain_location"
else
  fail "plain http ${PLAIN}/: HTTP $plain_code, Location '$plain_location'"
fi

# 1. The API answers without a session.
if health=$("${CURL[@]}" "$BASE/api/health") && [[ $health == *'"ok":true'* ]]; then
  ok "health ${health//\"/}"
else
  fail "health: $health"
fi

# 1b. An open network needs no login (29.3). Only meaningful when the machine
# running this script is inside OCD_OPEN_NETS — usually the box itself.
me_code=$("${CURL[@]}" -o "$TMP/me.json" -w '%{http_code}' "$BASE/api/me")
me_body=$(cat "$TMP/me.json")
OPEN_NETWORK=0
if [[ $me_code == 200 && $me_body == *'"auth":"network"'* ]]; then
  OPEN_NETWORK=1
  ok "open network needs no login ${me_body//\"/}"
else
  skip "open network needs no login (this client is outside OCD_OPEN_NETS)"
fi
if [[ -z $PASSWORD && $OPEN_NETWORK == 0 ]]; then
  echo "smoke: no password and this client is not on an open network (\`/api/me\` has no network auth)" >&2
  exit 2
fi

# 2. Login and the session cookie every other check needs — skipped on an open
# network when no password was given, because the address is the credential.
COOKIE=""
if [[ -z $PASSWORD ]]; then
  ok "login skipped: open network, no password given"
else
  LOGIN_JSON=$(printf '%s' "$PASSWORD" | SMOKE_USER="${SMOKE_USER:-}" node -e 'let body="";process.stdin.on("data",(chunk)=>(body+=chunk)).on("end",()=>{const request={password:body};if(process.env.SMOKE_USER)request.name=process.env.SMOKE_USER;process.stdout.write(JSON.stringify(request))})')
  printf '%s' "$LOGIN_JSON" > "$TMP/login-body.json"
  code=$("${CURL[@]}" -o "$TMP/login.json" -w '%{http_code}' -c "$JAR" \
    -H 'content-type: application/json' --data-binary @"$TMP/login-body.json" "$BASE/api/login")
  COOKIE=$(awk '$6 == "ocd_session" { print $6"="$7 }' "$JAR")
  if [[ $code == 200 && -n $COOKIE ]]; then
    ok "login (200 + session cookie)"
  else
    fail "login: HTTP $code $(head -c 200 "$TMP/login.json")"
    echo "smoke: stopping, nothing else can be checked without a session" >&2
    exit 1
  fi
fi

# 3–6. Symbols, candles, two sockets, the per-source state and the kv fan-out.
# Node 22+ carries a global WebSocket; the LAN certificate is accepted by
# turning its verification off, exactly like curl -k above.
printf '%s' "$COOKIE" > "$TMP/session-cookie"
NODE_TLS_REJECT_UNAUTHORIZED=$([[ $INSECURE == 1 ]] && echo 0 || echo 1) \
  node --no-warnings - "$BASE" "$TMP/session-cookie" <<'JS'
const [base, cookieFile] = process.argv.slice(2);
const cookie = cookieFile ? (await import("node:fs")).readFileSync(cookieFile, "utf8") : "";
let failed = false;
const ok = (text) => console.log(`ok    ${text}`);
const fail = (text) => {
  console.log(`FAIL  ${text}`);
  failed = true;
};
const skip = (text) => console.log(`skip  ${text}`);

if (typeof WebSocket !== "function") {
  fail("node 22 or newer is required (no global WebSocket)");
  process.exit(1);
}

const wsUrl = `${base.replace(/^http/, "ws")}/ws`;
// No cookie on an open network: `/ws` and the REST calls accept the address.
// `Origin` is what a browser always sends; the proxy must forward a `Host`
// that matches it, or the API refuses the socket as cross-origin (the whole
// terminal then stays disconnected while every other check still passes).
const headers = {
  ...(cookie ? { cookie } : {}),
  origin: new URL(base).origin,
};

async function connect(url) {
  return new Promise((resolve, reject) => {
    const socket = new WebSocket(url, Object.keys(headers).length > 0 ? { headers } : undefined);
    const queue = [];
    const waiters = [];
    socket.onmessage = (event) => {
      const message = JSON.parse(event.data);
      const waiter = waiters.shift();
      if (waiter) waiter(message);
      else queue.push(message);
    };
    socket.onerror = () => reject(new Error(`websocket error: ${url}`));
    socket.onopen = () => {
      socket.next = (timeoutMs) =>
        new Promise((next, stop) => {
          if (queue.length > 0) return next(queue.shift());
          const timer = setTimeout(() => stop(new Error(`no message in ${timeoutMs} ms`)), timeoutMs);
          waiters.push((message) => {
            clearTimeout(timer);
            next(message);
          });
        });
      const raw = socket.send.bind(socket);
      socket.send = (message) => raw(JSON.stringify(message));
      resolve(socket);
    };
  });
}

async function nextOfType(socket, type, timeoutMs) {
  for (;;) {
    const message = await socket.next(timeoutMs);
    if (message.t === type) return message;
  }
}

// ── symbols: every venue the resolver knows
let symbols = [];
let oandaPresent = false;
let ctraderPresent = false;
let ctraderMarket = "";

function validCandles(candles) {
  return (
    Array.isArray(candles) &&
    candles.length > 0 &&
    candles.every((candle, index) => {
      if (!candle || typeof candle !== "object") return false;
      const values = [candle.time, candle.open, candle.high, candle.low, candle.close, candle.volume];
      if (!values.every(Number.isFinite)) return false;
      if (
        candle.time <= 0 ||
        candle.open <= 0 ||
        candle.high <= 0 ||
        candle.low <= 0 ||
        candle.close <= 0 ||
        candle.volume < 0
      ) {
        return false;
      }
      if (candle.high < candle.low || candle.high < candle.open || candle.high < candle.close) return false;
      if (candle.low > candle.open || candle.low > candle.close) return false;
      return index === 0 || candle.time > candles[index - 1].time;
    })
  );
}

// 73.14: 100 H1 bars span 100 wall-clock hours. FX trades about 120/168 of the
// week, and a holiday week can lose most of that (42 bars on the ee59bfe
// deploy). A quarter of the market's normal open share still catches an empty
// or broken feed while letting a closed week pass.
function ctraderCandleFloor(market, limit) {
  const weeklyHours = market === "crypto" ? 168 : 120;
  return Math.max(1, Math.floor(limit * (weeklyHours / 168) * 0.25));
}
try {
  const response = await fetch(`${base}/api/symbols`, { headers });
  if (!response.ok) throw new Error(`HTTP ${response.status}`);
  symbols = await response.json();
  const counts = {};
  for (const symbol of symbols) {
    const venue = symbol.source ?? "unknown";
    counts[venue] = (counts[venue] ?? 0) + 1;
  }
  const names = new Set(symbols.map((symbol) => symbol.name));
  oandaPresent = names.has("EURUSD");
  // cTrader's `name` is the venue's own `EURUSD`; the terminal id carries the
  // venue, which is what a client sends.
  const ctrader = symbols.find((symbol) => symbol.id === "ctrader:EURUSD");
  ctraderPresent = Boolean(ctrader);
  ctraderMarket = ctrader?.market ?? "";
  const missing = ["binance", "bybit"].filter((venue) => !counts[venue]);
  if (!names.has("binance:BTCUSDT")) missing.push("binance:BTCUSDT");
  if (missing.length > 0) {
    fail(`symbols: missing ${missing.join(", ")} in ${JSON.stringify(counts)}`);
  } else {
    const summary = Object.entries(counts)
      .map(([venue, count]) => `${venue} ${count}`)
      .join(", ");
    ok(`symbols ${symbols.length} (${summary})`);
  }
  // A box without OANDA or cTrader credentials is a supported deployment,
  // not a failure (31.5).
  if (!oandaPresent) skip("symbols: no OANDA feed configured, FX checks skipped");
  if (!ctraderPresent) skip("symbols: no cTrader feed configured, ctrader:EURUSD checks skipped");
} catch (error) {
  fail(`symbols: ${error.message}`);
}

// ── candles from a market that trades right now
const btc = symbols.find((symbol) => symbol.name === "binance:BTCUSDT");
const trading = btc ?? symbols.find((symbol) => symbol.source !== "oanda") ?? symbols[0];
if (!trading) {
  fail("candles: no symbol to ask for");
} else {
  try {
    const query = new URLSearchParams({ symbol: trading.name, timeframe: "15m", limit: "3" });
    const response = await fetch(`${base}/api/candles?${query}`, { headers });
    const candles = response.ok ? await response.json() : [];
    if (candles.length !== 3 || !validCandles(candles)) {
      const count = Array.isArray(candles) ? candles.length : 0;
      fail(`candles ${trading.name}: HTTP ${response.status}, ${count} bars (malformed or wrong count)`);
    } else {
      ok(`candles ${trading.name} 15m: ${candles.length} bars, last close ${candles.at(-1).close}`);
    }
  } catch (error) {
    fail(`candles ${trading.name}: ${error.message}`);
  }
}

// ── 31.5: a hundred cTrader bars, scaled and ascending
if (ctraderPresent) {
  try {
    const query = new URLSearchParams({
      symbol: "ctrader:EURUSD",
      timeframe: "1h",
      limit: "100",
    });
    const response = await fetch(`${base}/api/candles?${query}`, { headers });
    const candles = response.ok ? await response.json() : [];
    const count = Array.isArray(candles) ? candles.length : 0;
    // A hundred bars are asked for; the venue sends only the hours that had
    // ticks, so a weekend or holiday inside the window leaves fewer than 100.
    // The floor comes from the market, not from the ask (73.14).
    const floor = ctraderCandleFloor(ctraderMarket, 100);
    if (!validCandles(candles)) {
      fail(`candles ctrader:EURUSD: HTTP ${response.status}, ${count} bars (malformed or empty)`);
    } else if (count < floor) {
      fail(`candles ctrader:EURUSD: HTTP ${response.status}, ${count} bars below market floor ${floor}`);
    } else {
      const last = candles.at(-1);
      ok(`candles ctrader:EURUSD 1h: ${candles.length} bars, last close ${last.close}`);
    }
  } catch (error) {
    fail(`candles ctrader:EURUSD: ${error.message}`);
  }
}

// ── one socket for the state and the ticks, a second for the kv fan-out
let ticks = null;
let kvSocket = null;
try {
  ticks = await connect(wsUrl);
  const state = await nextOfType(ticks, "state", 10_000);
  const sources = state.sources ?? {};
  const down = Object.entries(sources)
    .filter(([, value]) => value !== "connected")
    .map(([id, value]) => `${id}=${value}`);
  if (Object.keys(sources).length === 0) {
    fail("/ws state: no sources reported");
  } else if (down.length > 0) {
    fail(`/ws state: ${down.join(", ")}`);
  } else {
    ok(`/ws state: ${Object.keys(sources).length} sources connected (${Object.keys(sources).join(", ")})`);
  }
  const oandaConnected = sources["oanda:fx"] === "connected" || state.oanda === "connected";
  const wantEur = oandaConnected && oandaPresent;
  const ctraderConnected = sources["ctrader:fx"] === "connected";

  const wanted = [
    btc?.name,
    wantEur ? "EURUSD" : null,
    ctraderPresent ? "ctrader:EURUSD" : null,
  ].filter(Boolean);
  if (wanted.length > 0) ticks.send({ t: "interest", symbols: wanted });

  const deadline = Date.now() + 15_000;
  let gotBtc = false;
  let gotEur = false;
  let gotCt = false;
  const pending = () =>
    wantEur !== gotEur || (btc && !gotBtc) || (ctraderPresent && !gotCt);
  while (pending()) {
    if (Date.now() > deadline) break;
    let message;
    try {
      message = await ticks.next(Math.max(1_000, deadline - Date.now()));
    } catch {
      break;
    }
    if (message.t !== "tick") continue;
    if (!(message.ask >= message.bid)) {
      fail(`tick ${message.symbol}: ask ${message.ask} < bid ${message.bid}`);
      continue;
    }
    if (message.symbol === btc?.name && !gotBtc) {
      ok(`tick ${message.symbol}: ${message.bid}/${message.ask}`);
      gotBtc = true;
    }
    if (message.symbol === "EURUSD" && !gotEur) {
      ok(`tick EURUSD: ${message.bid}/${message.ask}`);
      gotEur = true;
    }
    if (message.symbol === "ctrader:EURUSD" && !gotCt) {
      ok(`tick ctrader:EURUSD: ${message.bid}/${message.ask}`);
      gotCt = true;
    }
  }
  if (btc && !gotBtc) fail(`tick ${btc.name}: none in 15 s`);
  if (wantEur && !gotEur) {
    // OANDA keeps the stream open while FX is closed and sends nothing.
    skip("tick EURUSD: oanda:fx connected, no tick in 15 s (market may be closed)");
  }
  if (ctraderPresent && !gotCt) {
    if (ctraderConnected) {
      skip("tick ctrader:EURUSD: ctrader:fx connected, no tick in 15 s (market may be closed)");
    } else {
      fail("tick ctrader:EURUSD: ctrader:fx is not connected");
    }
  }

  kvSocket = await connect(wsUrl);
  const key = "oc_smoke";
  const value = String(Date.now());
  const put = await fetch(`${base}/api/kv/${key}`, {
    method: "PUT",
    headers: { ...headers, "content-type": "application/json" },
    body: JSON.stringify({ value }),
  });
  if (!put.ok) throw new Error(`PUT /api/kv/${key} → ${put.status}`);

  const kvDeadline = Date.now() + 10_000;
  let kvEvent = null;
  while (kvDeadline > Date.now()) {
    let message;
    try {
      message = await kvSocket.next(kvDeadline - Date.now());
    } catch {
      break;
    }
    if (message.t === "kv" && message.key === key && Number.isInteger(message.rev)) {
      kvEvent = message;
      break;
    }
  }
  if (!kvEvent) {
    fail(`kv event: none for ${key} in 10 s`);
  } else {
    const read = await fetch(`${base}/api/kv/${key}`, { headers });
    const stored = read.ok ? await read.json() : null;
    if (!read.ok || stored?.value !== value) {
      fail(`kv value: GET /api/kv/${key} returned HTTP ${read.status}, value did not match`);
    } else {
      ok(`kv round trip: ${key} rev ${kvEvent.rev} delivered and value read back`);
    }
  }

  await fetch(`${base}/api/kv/${key}`, { method: "DELETE", headers }).catch(() => {});
} catch (error) {
  fail(`websocket: ${error.message}`);
} finally {
  ticks?.close();
  kvSocket?.close();
}

process.exit(failed ? 1 : 0);
JS
[[ $? == 0 ]] || FAILED=1

# 7. The five-failure lockout (last: it locks this IP for 60 s).
if [[ ${SMOKE_SKIP_LOCKOUT:-0} == 1 ]]; then
  echo "skip  lockout (SMOKE_SKIP_LOCKOUT=1)"
else
  wrong='{"password":"definitely-not-it"}'
  codes=()
  for _ in 1 2 3 4 5 6; do
    codes+=("$("${CURL[@]}" -o /dev/null -w '%{http_code}' -H 'content-type: application/json' \
      -d "$wrong" "$BASE/api/login")")
  done
  joined="${codes[*]}"
  first_five_ok=1
  for i in 0 1 2 3 4; do
    [[ ${codes[$i]} == 429 ]] && first_five_ok=0
  done
  if [[ $first_five_ok == 1 && ${codes[5]} == 429 ]]; then
    ok "lockout: ${joined} (this IP stays locked for 60 s)"
  else
    fail "lockout: ${joined}"
  fi
fi

if [[ $FAILED == 0 ]]; then
  echo "smoke: every check passed"
  exit 0
fi
echo "smoke: FAILED"
exit 1

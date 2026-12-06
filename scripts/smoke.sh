#!/usr/bin/env bash
# Post-deploy smoke test for the self-hosted terminal (docs/ROADMAP.md → 25.10).
# One line per check, non-zero exit if any fails. Run it after every deploy:
#
#   scripts/smoke.sh https://192.168.1.10:3443 "$OCD_PASSWORD"
#
#   SMOKE_INSECURE=1     accept the self-signed certificate (the LAN default)
#   SMOKE_SKIP_LOCKOUT=1 skip the five-failure check when re-running inside the
#                        60 s window it leaves behind on this IP
set -uo pipefail

BASE=${1:-}
PASSWORD=${2:-}
if [[ -z $BASE || -z $PASSWORD ]]; then
  echo "usage: scripts/smoke.sh <base-url> <password>" >&2
  exit 2
fi
BASE=${BASE%/}
for tool in curl node; do
  command -v "$tool" >/dev/null || { echo "smoke: $tool is required" >&2; exit 2; }
done

INSECURE=${SMOKE_INSECURE:-0}
CURL=(curl -sS --max-time 20)
[[ $INSECURE == 1 ]] && CURL+=(-k)

TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT
JAR=$TMP/cookies
FAILED=0

ok() { printf 'ok    %s\n' "$*"; }
fail() { printf 'FAIL  %s\n' "$*"; FAILED=1; }

# 1. The API answers without a session.
if health=$("${CURL[@]}" "$BASE/api/health") && [[ $health == *'"ok":true'* ]]; then
  ok "health ${health//\"/}"
else
  fail "health: $health"
fi

# 2. Login and the session cookie every other check needs.
LOGIN_JSON=$(node -e 'process.stdout.write(JSON.stringify({ password: process.argv[1] }))' "$PASSWORD")
code=$("${CURL[@]}" -o "$TMP/login.json" -w '%{http_code}' -c "$JAR" \
  -H 'content-type: application/json' -d "$LOGIN_JSON" "$BASE/api/login")
COOKIE=$(awk '$6 == "ocd_session" { print $6"="$7 }' "$JAR")
if [[ $code == 200 && -n $COOKIE ]]; then
  ok "login (200 + session cookie)"
else
  fail "login: HTTP $code $(head -c 200 "$TMP/login.json")"
  echo "smoke: stopping, nothing else can be checked without a session" >&2
  exit 1
fi

# 3–6. Symbols, candles, a live tick and the kv fan-out, all through node.
NODE_TLS_REJECT_UNAUTHORIZED=$([[ $INSECURE == 1 ]] && echo 0 || echo 1) \
  node --no-warnings - "$BASE" "$COOKIE" "$INSECURE" <<'JS'
const [base, cookie, insecure] = process.argv.slice(2);
let failed = false;
const ok = (text) => console.log(`ok    ${text}`);
const fail = (text) => {
  console.log(`FAIL  ${text}`);
  failed = true;
};

const wsUrl = `${base.replace(/^http/, "ws")}/ws`;
const headers = { cookie };

// ── a minimal websocket client (no dependency, the server's frames are plain)
async function connect(url) {
  const { connect: netConnect } = await import("node:net");
  const { connect: tlsConnect } = await import("node:tls");
  const { randomBytes } = await import("node:crypto");
  const target = new URL(url);
  const secure = target.protocol === "wss:";
  const port = Number(target.port || (secure ? 443 : 80));
  // A self-signed certificate carries the LAN IP as a SAN; node refuses to
  // send a servername that is an IP, so only name a hostname.
  const { isIP } = await import("node:net");
  const socket = secure
    ? tlsConnect({
        host: target.hostname,
        port,
        ...(isIP(target.hostname) ? {} : { servername: target.hostname }),
        rejectUnauthorized: insecure !== "1",
      })
    : netConnect({ host: target.hostname, port });

  const head = [
    `GET ${target.pathname || "/"} HTTP/1.1`,
    `Host: ${target.host}`,
    "Upgrade: websocket",
    "Connection: Upgrade",
    `Sec-WebSocket-Key: ${randomBytes(16).toString("base64")}`,
    "Sec-WebSocket-Version: 13",
    `Cookie: ${cookie}`,
    "",
    "",
  ].join("\r\n");

  let buffer = Buffer.alloc(0);
  let upgraded = false;
  const waiters = [];
  let closed = false;

  const frame = () => {
    if (buffer.length < 2) return null;
    const opcode = buffer[0] & 0x0f;
    const masked = (buffer[1] & 0x80) !== 0;
    let length = buffer[1] & 0x7f;
    let offset = 2;
    if (length === 126) {
      if (buffer.length < 4) return null;
      length = buffer.readUInt16BE(2);
      offset = 4;
    } else if (length === 127) {
      if (buffer.length < 10) return null;
      length = Number(buffer.readBigUInt64BE(2));
      offset = 10;
    }
    if (masked) offset += 4;
    if (buffer.length < offset + length) return null;
    const payload = Buffer.from(buffer.subarray(offset, offset + length));
    buffer = buffer.subarray(offset + length);
    return { opcode, payload };
  };

  const pump = () => {
    while (waiters.length > 0) {
      const next = frame();
      if (!next) return;
      if (next.opcode === 0x8) {
        closed = true;
        while (waiters.length > 0) waiters.shift().reject(new Error("server closed the socket"));
        return;
      }
      if (next.opcode !== 0x1) continue;
      const waiter = waiters.shift();
      try {
        waiter.resolve(JSON.parse(next.payload.toString()));
      } catch (error) {
        waiter.reject(error);
      }
    }
  };

  socket.on("data", (chunk) => {
    buffer = Buffer.concat([buffer, chunk]);
    if (!upgraded) {
      const end = buffer.indexOf("\r\n\r\n");
      if (end < 0) return;
      const head = buffer.subarray(0, end).toString();
      if (!head.startsWith("HTTP/1.1 101")) {
        throw new Error(`websocket upgrade refused: ${head.split("\r\n")[0]}`);
      }
      buffer = buffer.subarray(end + 4);
      upgraded = true;
    }
    pump();
  });
  socket.on("close", () => {
    closed = true;
    while (waiters.length > 0) waiters.shift().reject(new Error("socket closed"));
  });
  socket.on("error", (error) => {
    closed = true;
    while (waiters.length > 0) waiters.shift().reject(error);
  });

  await new Promise((resolve, reject) => {
    // On a TLS socket `connect` fires before the handshake and `secureConnect`
    // after it; listening to both sends the request twice.
    socket.once(secure ? "secureConnect" : "connect", () => socket.write(head));
    socket.once("error", reject);
    const timer = setInterval(() => {
      if (upgraded) {
        clearInterval(timer);
        resolve();
      }
    }, 5);
    setTimeout(() => {
      clearInterval(timer);
      if (!upgraded) reject(new Error("no websocket upgrade in 10 s"));
    }, 10_000);
  });

  const next = (timeoutMs) =>
    new Promise((resolve, reject) => {
      let timer = null;
      const waiter = {
        resolve: (value) => {
          clearTimeout(timer);
          resolve(value);
        },
        reject: (error) => {
          clearTimeout(timer);
          reject(error);
        },
      };
      timer = setTimeout(() => {
        reject(new Error(`no message in ${timeoutMs} ms`));
      }, timeoutMs);
      waiters.push(waiter);
      pump();
      if (closed) waiter.reject(new Error("socket closed"));
    });

  const send = (text) => {
    const payload = Buffer.from(text);
    const key = randomBytes(4);
    const masked = Buffer.from(payload);
    for (let index = 0; index < masked.length; index += 1) masked[index] ^= key[index % 4];
    let header;
    if (payload.length < 126) {
      header = Buffer.from([0x81, 0x80 | payload.length]);
    } else {
      header = Buffer.alloc(4);
      header[0] = 0x81;
      header[1] = 0x80 | 126;
      header.writeUInt16BE(payload.length, 2);
    }
    socket.write(Buffer.concat([header, key, masked]));
  };

  return { next, send, close: () => socket.end() };
}

// ── symbols: every venue the resolver knows, plus an OANDA name
let symbols = [];
try {
  const response = await fetch(`${base}/api/symbols`, { headers });
  if (!response.ok) throw new Error(`HTTP ${response.status}`);
  symbols = await response.json();
  const counts = {};
  for (const symbol of symbols) {
    const venue = symbol.source ?? "unknown";
    counts[venue] = (counts[venue] ?? 0) + 1;
  }
  const missing = ["oanda", "binance", "bybit"].filter((venue) => !counts[venue]);
  const names = new Set(symbols.map((symbol) => symbol.name));
  if (!names.has("EURUSD")) missing.push("EURUSD");
  if (missing.length > 0) {
    fail(`symbols: missing ${missing.join(", ")} in ${JSON.stringify(counts)}`);
  } else {
    const summary = Object.entries(counts)
      .map(([venue, count]) => `${venue} ${count}`)
      .join(", ");
    ok(`symbols ${symbols.length} (${summary})`);
  }
} catch (error) {
  fail(`symbols: ${error.message}`);
}

// ── candles from a market that trades right now (crypto first: FX is closed
//    at the weekend)
const crypto = symbols.filter((symbol) => symbol.source !== "oanda");
const trading =
  crypto.find((symbol) => symbol.name.endsWith(":BTCUSDT")) ??
  crypto.find((symbol) => symbol.market === "spot") ??
  crypto[0] ??
  symbols[0];
if (!trading) {
  fail("candles: no symbol to ask for");
} else {
  try {
    const query = new URLSearchParams({ symbol: trading.name, timeframe: "15m", limit: "3" });
    const response = await fetch(`${base}/api/candles?${query}`, { headers });
    const candles = response.ok ? await response.json() : [];
    const ascending = candles.every(
      (candle, index) => index === 0 || candle.time > candles[index - 1].time,
    );
    if (candles.length !== 3 || !ascending || !candles.every((candle) => candle.close > 0)) {
      fail(`candles ${trading.name}: HTTP ${response.status}, ${candles.length} bars`);
    } else {
      ok(`candles ${trading.name} 15m: ${candles.length} bars, last close ${candles.at(-1).close}`);
    }
  } catch (error) {
    fail(`candles ${trading.name}: ${error.message}`);
  }
}

// ── one live tick, then a kv change delivered to this same socket
let socket = null;
try {
  socket = await connect(wsUrl);
  socket.send(JSON.stringify({ t: "interest", symbols: [trading?.name ?? "EURUSD"] }));

  const deadline = Date.now() + 15_000;
  for (;;) {
    const message = await socket.next(Math.max(1_000, deadline - Date.now()));
    if (message.t !== "tick") continue;
    if (!(message.ask >= message.bid)) {
      fail(`tick ${message.symbol}: ask ${message.ask} < bid ${message.bid}`);
    } else {
      ok(`tick ${message.symbol}: ${message.bid}/${message.ask}`);
    }
    break;
  }

  const key = "oc_smoke";
  const value = String(Date.now());
  const put = await fetch(`${base}/api/kv/${key}`, {
    method: "PUT",
    headers: { ...headers, "content-type": "application/json" },
    body: JSON.stringify({ value }),
  });
  if (!put.ok) throw new Error(`PUT /api/kv/${key} → ${put.status}`);

  const kvDeadline = Date.now() + 10_000;
  for (;;) {
    const message = await socket.next(Math.max(1_000, kvDeadline - Date.now()));
    if (message.t === "kv" && message.key === key) break;
  }
  ok(`kv round trip: ${key} delivered to a second socket`);

  await fetch(`${base}/api/kv/${key}`, { method: "DELETE", headers });
} catch (error) {
  fail(`websocket: ${error.message}`);
} finally {
  socket?.close();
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
  if [[ ${codes[5]} == 429 ]]; then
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

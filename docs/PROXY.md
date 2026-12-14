# Outbound proxies (section 66)

The terminal can leave through a proxy. It never has one by itself: with no
profile and no `ALL_PROXY` in the environment, every call goes direct.

## A profile

Settings → Sources → Proxies creates one. A profile is:

| Field | Meaning |
|---|---|
| `name` | A label the owner reads; unique per owner |
| `kind` | `http` (CONNECT), `socks5` (the terminal resolves the name) or `socks5h` (the proxy resolves it, local DNS skipped) |
| `host`, `port` | Where the proxy listens, as the box sees it |
| `username` | Optional; a password without a username is refused |
| `password` | Written to the secret store, never to the row, never echoed back |

`POST /api/proxies/{id}/test` runs the terminal's own handshake to a host the
owner types, so the answer is what the feed would see. The result is remembered
on the profile (`lastTestAt`, `lastTestError`) and shown in the Sources list.
Editing a profile clears that memory: a changed address has never been tested.

A profile is created with the API's own field names. This example is parsed by
the test suite, so it cannot drift from the schema:

```json
{
  "name": "box",
  "kind": "socks5h",
  "host": "203.0.113.10",
  "port": 1080,
  "username": "<proxy-user>",
  "password": "change-me"
}
```

## Routing rules

`kv oc_proxy` holds the global default and the `noProxy` list. It is seeded once
from `ALL_PROXY`/`NO_PROXY`; the seeded profile appears as a normal row named
`ALL_PROXY` and can be edited or deleted.

A source or account stores `proxy_id`:

- absent or empty → the global default;
- `direct` → no proxy, whatever the global default says;
- a profile id → that profile.

A named profile that no longer exists, a corrupt `oc_proxy` value or an
unreadable column fails the call closed: the terminal does not guess its way to
a direct connection. `NO_PROXY` is a host-suffix bypass, read the way `curl`
reads it. An account or source with no route of its own follows the global
default, so changing that moves every such row at once: it is an admin action
on `kv oc_proxy`, not a per-row PIN change.

Changing a **live** account's route is a trading decision, not a settings
change. It needs a password session (an API token is refused) and the trading
PIN. The change writes an audit row naming the
profile; neither the password nor the PIN appears in it. A paper or simulated
account needs the session only.

If the proxy fails, the row says `proxy_error` with the class of the failure
(`connect`, `auth`, `timeout`, …) and the feed reconnects with backoff. It
**never** goes direct by itself. A row may opt into `fallback: direct`; that is
off by default, is shown on the row, and a live account's switch needs the PIN
as well. With it on, a failed tunnel is logged and the dial retried direct while
the row keeps saying `proxy_error` — the owner still has a broken proxy.

## A worked example

The owner runs a small server he controls and a SOCKS5 daemon on it, reachable
from the box over the network. He creates the profile above, tests it against
`api-fxpractice.oanda.com`, and attaches it to the OANDA source in Settings →
Sources. The Sources row then reads `Global default — box (socks5h)` (or just
`box (socks5h)` when it is set on the source itself), and the feed's next dial
leaves through the tunnel. The same profile can be attached to a trading
account; that change asks for the PIN.

## A local proxy client

A proxy client the owner installs himself — mihomo, xray or anything else that
listens on `localhost` — works the same way: run it on the box, point a profile
at its `localhost` port, press Test, attach it. The terminal does **not**
install, configure, start or update such a client, reads none of its
configuration, and no roadmap step plans to. If the client stops, the row shows
`proxy_error`; the terminal will not quietly route around it.

## What is logged

Profile changes, a route change on an account, the class of a failed dial, the
test result and its duration. Never a password, a token or the PIN; the audit
redactor drops any field whose key looks like one, and the row stores only
whether a password exists.

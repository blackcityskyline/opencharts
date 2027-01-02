# Operations: builder wallet, revenue and incidents

Everything here concerns the **builder wallet**: the address in `VITE_HL_BUILDER_ADDRESS` that Hyperliquid (HL) credits with platform fees. Scripts live in `scripts/builder/` and run with `tsx`.

| command | purpose |
|---|---|
| `npm run builder:health` | wallet and config checks, non-zero exit on failure |
| `npm run builder:revenue` | per-day / per-market / per-side revenue from HL's per-fill CSVs |
| `npm run builder:reconcile` | compare CSV totals with `builderRewards` from the info API |
| `npm run builder:claim` | claim rewards (dry run unless `--execute`) |

Pass script flags after `--`, e.g. `npm run builder:revenue -- --from 20261101 --to 20261107`.

## 1. Builder wallet setup

1. **Create a dedicated key.** Never reuse a personal or trading wallet. Generate it offline, ideally on a hardware wallet. The only time the private key must be online is when you run `builder:claim`.
2. **Fund it with at least 100 USDC of perps account value.** HL requires a builder to hold at least 100 USDC in its perps account to receive fees. Deposit via the Hyperliquid app (Arbitrum USDC). Keep a buffer: `builder:health` warns below 150 and fails below 100.
3. **Use standard account mode.** Do not enable unified account or portfolio margin on this address. `builder:health` checks the `userAbstraction` info request and fails unless the mode is `disabled` or `default` (both are standard).
4. **Set the address** in the front-end build (`VITE_HL_BUILDER_ADDRESS`) and for scripts (`HL_BUILDER_ADDRESS`). Use lowercase in anything you type by hand: the stats bucket is case sensitive and the scripts reject mixed case.
5. **Test on testnet first**: `VITE_HL_NETWORK=testnet` and `HL_NETWORK=testnet`, then run `builder:health`.
6. **Do not let the balance drift down.** Claimed rewards can be withdrawn, but never withdraw below 100 USDC of account value or fees stop accruing.

### Environment variables

See `.env.example` for the full list. Scripts read:

| variable | needed by | notes |
|---|---|---|
| `HL_NETWORK` | all | `mainnet` (default) or `testnet`; falls back to `VITE_HL_NETWORK` |
| `HL_BUILDER_ADDRESS` | all | falls back to `VITE_HL_BUILDER_ADDRESS` |
| `VITE_HL_BUILDER_FEE` | health | validated: integer 0..100 |
| `HL_TEST_USER` | health | an address that approved the builder; checks `maxBuilderFee` |
| `HL_BUILDER_PRIVATE_KEY` | claim only | secret. Never logged; errors are redacted. Refuses to run if missing or if it does not match the builder address |

## 2. Revenue reporting

`builder:revenue` downloads `https://stats-data.hyperliquid.xyz/Mainnet/builder_fills/{lowercase_address}/{YYYYMMDD}.csv.lz4` for each UTC day, decodes the LZ4 frame, and aggregates by day, market and side. It prints tables and writes `builder-reports/revenue-<from>-<to>.{csv,json}`. Days with no fills return 404 and are skipped. The default window is the last 7 complete UTC days (today's file is not published yet).

Columns observed in the files (verified 2026-11):

```
time,user,coin,side,px,sz,crossed,special_trade_type,tif,is_trigger,counterparty,closed_pnl,twap_id,builder_fee
```

`builder_fee` is in USDC. HL does not document this schema, so the parser resolves columns by name, prints the discovered columns on every run, and fails loudly if no builder-fee-like column exists. If HL renames columns, the failure message lists what it found. `side` is HL's raw value (`Bid`/`Ask`).

`builder:reconcile --from <first fill day>` compares the CSV total with `referral.builderRewards`. It assumes `builderRewards` is cumulative since the address first earned fees (strongly suggested by live data, where a one-week CSV total is a tiny fraction of the cumulative figure), so `--from` must be the first day with fills. Drift above 1% exits with code 2. Small drift is expected if you run it right after midnight UTC, before the previous day's file is published.

## 3. Claiming

```
HL_BUILDER_PRIVATE_KEY=0x... npm run builder:claim              # dry run: prints balances only
HL_BUILDER_PRIVATE_KEY=0x... npm run builder:claim -- --execute  # signs claimRewards
```

It prints `unclaimedRewards`, `claimedRewards`, `builderRewards` and perps account value before and after. The `claimRewards` action is an L1 action signed with the builder key.

**Cadence:** weekly is plenty. More often costs nothing but adds key exposure. Always run `builder:health` afterwards so you confirm the wallet is still above 100 USDC.

Do not put the private key in CI for routine runs. If you do automate claims, use a dedicated environment with required reviewers and a key that holds nothing beyond the 100 USDC minimum.

## 4. Monitoring and cron

Suggested schedule (UTC):

| job | when | alert on |
|---|---|---|
| `builder:health` | every 30 min | non-zero exit |
| `builder:revenue` | daily 01:00 | missing days when you expect volume |
| `builder:reconcile --from <first day>` | daily 02:00 | exit code 2 |

crontab:

```
*/30 * * * * cd /srv/openbroker && HL_BUILDER_ADDRESS=0x... HL_TEST_USER=0x... VITE_HL_BUILDER_FEE=50 npm run -s builder:health || /usr/local/bin/notify "builder health failed"
0 1 * * *   cd /srv/openbroker && HL_BUILDER_ADDRESS=0x... npm run -s builder:revenue
```

A sample GitHub Actions workflow (not activated; copy to `.github/workflows/builder-health.yml` to use). It needs no secrets other than values you consider non-sensitive; addresses are public.

```yaml
name: builder-health
on:
  schedule:
    - cron: "*/30 * * * *"
  workflow_dispatch:
jobs:
  health:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - uses: actions/setup-node@v4
        with:
          node-version: 20
          cache: npm
      - run: npm ci
      - run: npm run builder:health
        env:
          HL_NETWORK: mainnet
          HL_BUILDER_ADDRESS: ${{ vars.HL_BUILDER_ADDRESS }}
          HL_TEST_USER: ${{ vars.HL_TEST_USER }}
          VITE_HL_BUILDER_FEE: ${{ vars.VITE_HL_BUILDER_FEE }}
  revenue:
    runs-on: ubuntu-latest
    if: github.event_name == 'workflow_dispatch'
    steps:
      - uses: actions/checkout@v4
      - uses: actions/setup-node@v4
        with:
          node-version: 20
          cache: npm
      - run: npm ci
      - run: npm run builder:revenue
        env:
          HL_BUILDER_ADDRESS: ${{ vars.HL_BUILDER_ADDRESS }}
      - uses: actions/upload-artifact@v4
        with:
          name: builder-revenue
          path: builder-reports/
```

Never add `HL_BUILDER_PRIVATE_KEY` to this workflow.

## 5. Kill switch and dynamic fee

Set `VITE_FEE_CONFIG_URL` at build time to a JSON file you control:

```json
{ "enabled": true, "feeTenthsBp": 50, "message": "Platform fee reduced this week" }
```

- `enabled: false` makes `getBuilderParam()` return nothing, so orders go out with no builder fee.
- `feeTenthsBp` overrides the compiled fee, clamped to 100.
- `message` is shown as a banner (`useFeeConfigStore`).
- The app polls every 60 seconds (`startFeeConfigPolling` in `src/hyperliquid/feeConfig.ts`).

**Failure policy is fail-open.** If the file cannot be fetched, the app keeps the last good value, or the compiled default if it never succeeded. So the kill switch only works while the config host is reachable and a tab is polling; a user who already has the app open picks it up within about a minute. If you need an unconditional off, rebuild and redeploy with `VITE_HL_BUILDER_FEE=0`.

## 6. Incident runbook

### Turn fees off now
1. Set `"enabled": false` in the remote config (fast, ~1 min for open tabs).
2. If the config host is down or you need certainty: rebuild and deploy with `VITE_HL_BUILDER_FEE=0` (or empty `VITE_HL_BUILDER_ADDRESS`).
3. Confirm with a small test order; fills in the next CSV should show no `builder_fee`.

### Orders fail with a builder-fee error
Symptom: orders rejected with text like "Builder fee has not been approved." (matched by `isBuilderFeeApprovalError`; the exact wording is community-observed and not in HL's docs, so the matcher is deliberately loose. Confirm on testnet.)
Causes and fixes:
- The user never approved us, or approved less than the current fee. Re-run the approval flow (`approveBuilderFee`) for the current fee.
- You **raised** the fee. Every existing user's approval is for the old maximum, so their orders fail until they re-approve. Lowering never breaks anyone. When raising: announce it, and make the trading flow catch `isBuilderFeeApprovalError` and route to the approval prompt. Roll back by lowering `feeTenthsBp` in the remote config if the error rate spikes.
- Check an individual user: `npm run builder:health -- --test-user 0x...`.

### Fees stopped accruing
Run `builder:health`. Usual causes: perps account value fell below 100 USDC, the wallet was switched to unified or portfolio-margin mode, or the address in the build is wrong. Re-deposit or switch back, then confirm with the next day's CSV.

### Hyperliquid outage
Orders will fail regardless of fees; nothing to do on our side except surface HL's status. After recovery run `builder:health`, and later `builder:reconcile`, since reporting files can lag.

### Key suspected compromised
Move any claimed funds to a new key immediately (claim first if you still control it), ship a build with the new address, and expect users to re-approve the new builder. Treat the old address as burned.

### Reconcile drift
Check `--from` (must be the first day with fills), that the range ends before today, and that no days failed to download (the script lists empty days). If drift persists with a correct range, the `builderRewards` semantics may have changed; compare against the claim before/after numbers.

## 7. Key handling checklist

- Dedicated key, hardware wallet if possible, never in `.env` files or in the front-end bundle (`VITE_*` is public).
- `builder:claim` reads the key only from the environment, never prints it, and redacts 32-byte hex in errors.
- Rotate if it ever touches a shared machine or a CI log.

## 8. Hosted site and HTTPS

`deploy/deploy.sh` mirrors `main` and the prebuilt `deploy` branch on the LAN
host, then starts the nginx container from `deploy/docker-compose.yml`:

| URL | purpose |
|---|---|
| `http://<host>:3001` | static site; every path 301s to the same path on `:3443` |
| `https://<host>:3443` | the terminal, `/api/` and `/ws`; the only place login works |

The certificate is self-signed and generated by `deploy.sh` on first run into
`deploy/certs/` (git-ignored, private key included, mode 600). It carries a SAN
for `opencharts.local` and the host's current LAN address, so `https://<lan-ip>:3443`
validates after the browser warning is accepted; the page is a secure context
from then on. If the host's address changes, delete `deploy/certs/` and re-run
`deploy.sh` so the SAN is regenerated.

Why it exists: `navigator.clipboard` is only defined in a secure context, and
`http://192.168.x.x` is not one. Chart snapshot → Copy image silently falls back
to copying the page link there; over HTTPS it writes the PNG.

## 9. Post-deploy smoke test

Run after every deploy, from any machine that can reach the host:

```bash
SMOKE_INSECURE=1 scripts/smoke.sh https://$OCD_HOST:3443 "$OCD_PASSWORD"
```

`deploy/deploy.sh` runs this automatically as a temporary non-owner user
(`SMOKE_USER=<name>` in the script) and removes the user afterwards, pass or
fail. For a manual run `SMOKE_USER` may name another account; unset means the
owner. `SMOKE_INSECURE=1` accepts the self-signed certificate; omit it behind a
real one. Pass the password in the environment, never as a literal that lands
in a shell history shared with others.

| check | what it proves |
|---|---|
| health | the API process is up and answers without a session |
| login | the password works and a session cookie is issued |
| symbols | `/api/symbols` lists OANDA plus every reachable crypto venue; each `source:*` count is printed, and `EURUSD` missing is a `skip`, not a failure |
| candles | a symbol that trades right now serves ascending, positive bars |
| state | `/ws` reports `connected` for every configured source, printed by id |
| tick | one live tick arrives for `binance:BTCUSDT` (and for `EURUSD` while OANDA is connected; silence there is a `skip`) |
| kv | a `PUT` reaches a **second** websocket client (the sync fan-out works) |
| lockout | five wrong passwords answer 401 and the sixth answers 429 |

One line per check, non-zero exit on any failure, so it doubles as a CI-style
gate. The candle check picks `BTCUSDT` when the feed offers it (crypto trades
around the clock; FX is closed at the weekend). The lockout check runs last
because it locks the caller's IP for 60 seconds; `SMOKE_SKIP_LOCKOUT=1` skips
it when re-running inside that window.

### ocd API

The same compose file runs `opencharts-api`, the static `ocd` image CI publishes
to `ghcr.io/blackcityskyline/ocd:latest`. It listens on 8787 inside the compose
network only; nginx forwards `/api/` and `/ws` **only on 443**. Port 80 answers
`301 https://$host:3443$request_uri`, because the session cookie is `Secure`
and the password must not cross the network in clear: a login over plain HTTP
would silently lose its cookie. Open `https://<host>:3443` once and accept the
certificate; the browser then keeps the session on that origin.

Configuration is `deploy/.env.api` (git-ignored). Start from
`deploy/.env.api.example` and fill in `OCD_PASSWORD` — `ocd` refuses to start
without it — plus the OANDA practice token and, optionally, Telegram. The SQLite
file lives in the `ocd-data` volume; `OCD_SYMBOLS` is the always-on watchlist.

```bash
cd ~/opencharts/deploy
docker compose logs -f api
docker compose restart api
curl -fsSk https://<host>:3443/api/health   # through nginx; self-signed cert
```

`deploy.sh` pulls both images, checks `ocd schema-status`, takes a backup only
when a migration is pending, tags the previous image as the rollback tag, runs
`ocd migrate-check` on a temporary copy of the newest snapshot, rolls out,
waits for `/api/health`, runs `scripts/smoke.sh` on a temporary user it then
removes, and prints the ten-line summary. It refuses to run without
`deploy/.env.api`.

The static site does not depend on the API: nginx resolves `api` at request
time, so an `ocd` restart or crash makes `/api/` answer 502 while the terminal
still loads, and a new container is picked up without restarting nginx.

The `api` service has a `256m` memory limit: the old `96m` killed
`ocd backup create` inside the container. The check migrates the copy of the
newest snapshot in `/data/backups/` and compares row counts of `trades`,
`trade_fills`, `trade_tags`, `notes`, `attachments` and `links` before and
after; any change stops the deploy before the live database is touched. A
fresh box with no snapshot and no pending migration skips the check; a pending
migration always backs up first.

### Master key

The encrypted secret store (Roadmap 39.1) uses one key: 32 random bytes in a
file named by `OCD_MASTER_KEY_FILE`. It lives in the `ocd-data` volume, outside
the database file, and never enters git. Create it once, before the first
deploy that sets the variable:

```bash
docker exec opencharts-api sh -c \
  'test -s /data/master.key || head -c 32 /dev/urandom > /data/master.key; chmod 600 /data/master.key'
docker exec opencharts-api sh -c 'wc -c < /data/master.key; ls -l /data/master.key'
```

Both lines must print `32` and `-rw-------`. A missing or short file stops the
API at start with a message naming `OCD_MASTER_KEY_FILE`; every secret stored
under a different key fails authentication rather than decrypting to garbage.
Back the key up with the volume: losing it loses the stored account secrets,
not the market data or the kv rows.

### Archive (candles and statistics)

`opencharts-api` archives M1 bars into the same SQLite file (`archive_candles`),
for charts (`/api/archive/candles`), statistics (`/api/stats/range`) and nothing
else. `OCD_ARCHIVE_SYMBOLS` picks the set (default: configured crypto plus
`EURUSD`, `GBPUSD`, `XAUUSD`, `NAS100_USD`) and `OCD_ARCHIVE_DAYS` the depth
(default 365). A backfill never starts from the terminal; the only triggers are
the server start, a set change and an explicit request:

```bash
# replace the set (string = OCD_ARCHIVE_DAYS, object = own depth)
curl -fsSk -b "$JAR" -H 'content-type: application/json' \
  -d '{"symbols":[{"symbol":"binance:BTCUSDT","days":730},"EURUSD"]}' \
  https://<host>:3443/api/archive/symbols
# drop a removed symbol's rows instead of keeping them
curl -fsSk -b "$JAR" -X PUT '.../api/archive/symbols?purge=1' -d '{"symbols":[]}' ...
# one symbol, from a given UTC second (default: its configured days)
curl -fsSk -b "$JAR" -H 'content-type: application/json' \
  -d '{"symbol":"EURUSD","from":1767225600}' https://<host>:3443/api/archive/backfill
# progress: rows, range, gaps, and why a job is queued/running
curl -fsSk -b "$JAR" https://<host>:3443/api/archive/status
```

Jobs take at most half of each venue's request rate and run one at a time,
oldest hole first; live candles and the terminal keep the other half. Settings →
Data in the terminal shows the same status.

### Archive rebuild and integrity check

`aa9a383` fixed instrument resolution in the archive; rows written before it
could hold another instrument's prices. Migration `0016_meta.sql` marks a
database that already had rows `pending`, and the server then wipes the archive
once at start and refills it from the configured sources. A fresh database is
marked `done` and never purges anything; the marker lives in `meta` as
`archive_rebuilt_after_id_fix`.

Every six hours, and once as soon as the job queue drains, the server compares
20 random stored minutes of the last 30 days per symbol with its venue, exactly
in ticks. `/api/archive/status` shows `checked`, `mismatches` and `lastCheck` per
symbol; a mismatch writes a `warn` log with the symbol and the minute, drops
that hour and queues it as a `repair` job. Settings → Data shows the same
numbers.

## 10. Backups

The box snapshots itself; the laptop pulls, verifies and restores. The box never
pushes and holds no credential to the laptop's disk: every remote step is the
operator's own `ssh` (53.2–53.3).

```bash
# once, to get a key pair for ssh to the box
ssh-keygen -t ed25519 -f ~/.ssh/ocd-box -N ''
ssh-copy-id -i ~/.ssh/ocd-box.pub <box-user>@$OCD_HOST

# the snapshot the box just took, copied to the laptop, verified, restored
ocd-cli backup pull --from <box-user>@$OCD_HOST \
  --remote /data --local ~/.local/share/ocd-backups
ocd-cli backup verify 2026-12-11T08-00-00Z
ocd-cli backup restore 2026-12-11T08-00-00Z --to /tmp/ocd-restore
```

`pull` creates a snapshot on the box (`ocd backup create --json`, three kept),
copies it and the attachments the laptop does not have, verifies every sha256,
and writes the box's `master.key` once as `master.key.enc` (argon2id +
XChaCha20-Poly1305, passphrase only). It keeps the newest 14 days and 8 weeks on
the laptop. `OCD_CLI_BOX`, `OCD_CLI_REMOTE_DIR`, `OCD_CLI_BACKUP_DIR`,
`OCD_CLI_REMOTE_CMD` (`docker exec opencharts-api ocd` when the binary is inside
the container) and `OCD_CLI_PASSPHRASE` (for a timer) are the inputs.

The passphrase is never an argument and never leaves the laptop. A pull that
cannot reach the box exits non-zero with one line and changes nothing.

### Daily pull on the laptop

`systemd` user timer — runs at boot and once a day, and `Persistent=true`
catches up after the laptop wakes:

```ini
# ~/.config/systemd/user/ocd-backup.service
[Unit]
Description=Pull the OCD backup from the box

[Service]
Type=oneshot
Environment=OCD_CLI_BOX=<box-user>@<box>
Environment=OCD_CLI_REMOTE_DIR=/data
# Prefer the keychain or a 0600 EnvironmentFile over a literal here.
EnvironmentFile=%h/.config/ocd-backup.env

[Install]
WantedBy=default.target
```

```ini
# ~/.config/systemd/user/ocd-backup.timer
[Unit]
Description=Daily OCD backup

[Timer]
OnBootSec=5min
OnUnitActiveSec=1d
Persistent=true
RandomizedDelaySec=10min

[Install]
WantedBy=timers.target
```

```bash
systemctl --user daemon-reload
systemctl --user enable --now ocd-backup.timer
systemctl --user list-timers ocd-backup.timer
```

The same pull from cron (no user session, so the env file must carry the
variables):

```cron
17 3 * * *  . $HOME/.config/ocd-backup.env && ocd-cli backup pull >> $HOME/.local/share/ocd-backups/pull.log 2>&1
@reboot     sleep 300 && ocd-cli backup pull >> $HOME/.local/share/ocd-backups/pull.log 2>&1
```

Settings → Data shows the newest snapshot's age from
`GET /api/admin/backup/status`, red past three days (`text-red-500`, "no backup
for N days"). If it is red, the timer did not run: check `pull.log` and
`systemctl --user status ocd-backup.timer`.

### Rolling back the per-user secret keys (69.7)

From 69.7 on, a credential is encrypted with a key derived from `master.key`
and the row's owner. A build from before 69.7 reads only master-key rows, so
swapping the image back after the new one has started would make every feed
credential fail authentication. Undo the deploy in this order:

1. Run the **new** image once with `OCD_SECRET_KEY_MODE=master`; it moves every
   user-keyed row back to the master key at startup and logs
   `moved N secrets (master key), 0 left`.
2. Swap in the older image.

The same variable is the only switch there is: with it unset (or any other
value) the new image moves the owner's rows forward. Both directions are
idempotent, a row that does not decrypt is left in place and counted instead
of stopping the run, and a snapshot taken before step 1 restores the pre-69.7
state as well.

### When the master key is lost

The box's `master.key` is the only key to the `secrets` table (every feed
credential, every broker token). A snapshot never contains it on purpose. If the
sealed `master.key.enc` and its passphrase are both gone, **the encrypted rows
cannot be recovered — not by this project, not by anyone.** The journal, the
archive, the trades and the accounts are intact; every encrypted secret must be
entered again:

1. Generate a new key on the box: 32 random bytes at `OCD_MASTER_KEY_FILE`
   (`/data/master.key`), mode 0600.
2. Start the box; its secret store opens fresh (the old rows are
   undecryptable and stay in place).
3. In Settings → Data sources, replace every credential (OANDA practice token
   and account id, cTrader client/access/refresh tokens, broker keys) and press
   "Test" on each.
4. Take a snapshot and pull it, so the next loss is only a passphrase away.

Do not regenerate the key to "fix" an authentication error: if the file was
merely replaced, the old rows are lost; if it was a wrong passphrase, the file
is fine.

### Quarterly restore drill

Once a quarter, on the laptop, with the box untouched:

- [ ] `ocd-cli backup pull` — the run prints a snapshot name and a non-zero
      fetched/skipped count; no `ssh` error.
- [ ] `ocd-cli backup verify <snapshot>` — every hash matches, `integrity_check`
      says `ok`, and the counts look like the live box.
- [ ] `ocd-cli backup restore <snapshot> --to /tmp/ocd-drill-<date>` — counts
      match `verify`, `master.key` is written, attachments are present.
- [ ] Start a scratch server on the restored directory (`OCD_DATA_DIR`,
      `OCD_DB`, `OCD_MASTER_KEY_FILE`) and open Settings → Data sources: the
      stored credentials decrypt (the form says `ok`, not `auth failed`).
- [ ] Delete `/tmp/ocd-drill-<date>`; the drill never touches the box or the
      live data directory.

## 11. Liveness

The box tells an outside service it is alive, and tells the owner when a feed
goes quiet. Both are configured in Settings → Notifications and stored as the
`oc_watch` kv row; nothing is an environment variable.

1. Create a check on the dead-man's-switch service the owner chose (for
   example healthchecks.io, period one minute, grace a few minutes) and copy
   its ping URL.
2. Settings → Notifications → Heartbeat URL: paste `https://hc-ping.com/…`,
   Save. `ocd` GETs it once a minute. Empty is off. A wrong URL is a log line,
   not a stalled server.
3. Same form: "Tell me when a source has not ticked for N minutes" (default 2).
   A silent source sends one Telegram/Web Push message, and one more when its
   ticks return — not one per check. Settings → Data → Sources shows
   "tick 4 s ago" or "no tick yet" per source; a red-ish `unreachable` status
   there means the credential or the venue, not the heartbeat.

If the outside check turns red, the box or its network is down; that is what the
heartbeat is for. If it stays green while a chart is frozen, the box is alive
and a feed is down — the outage message (or the Sources page) says which.

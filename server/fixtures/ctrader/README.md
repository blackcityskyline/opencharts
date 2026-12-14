# cTrader fixtures

Four response payloads captured from the owner's **demo** account on
`wss://demo.ctraderapi.com:5036` (Pepperstone - Europe, `traderLogin` <account-login>,
`ctidTraderAccountId` <ctid>) while writing 31.2. One file per response:

| file | message |
|---|---|
| `app-auth-res.json` | `2101 ProtoOAApplicationAuthRes` (empty object on success) |
| `account-list-res.json` | `2150 ProtoOAGetAccountListByAccessTokenRes` |
| `account-auth-res.json` | `2103 ProtoOAAccountAuthRes` |
| `error-res.json` | `2142 ProtoOAErrorRes`, from an account list with a token the venue does not know |
| `symbols-res.json` | `2115 ProtoOASymbolsListRes` — **trimmed** to 25 of the 6 472 symbols (first 20 ids plus EURUSD, GBPUSD, USDJPY, XAUUSD, XAGUSD, US500, US30, NAS100_USD, DE40, XPTUSD); every kept entry is byte-identical to the response |
| `symbols-by-id-res.json` | `2117 ProtoOASymbolByIdRes` for the same 25, each entity cut to `symbolId, digits, pipPosition, lotSize` |
| `trendbars-res.json` | `2138 ProtoOAGetTrendbarsRes`, EURUSD H1, the 99 bars of the last 30 hours |

The capture tool removed every token-bearing key (`accessToken`,
`refreshToken`, `clientSecret`) and blanked any string that held a credential,
so nothing here is secret and no value has to be rotated. The envelope
(`clientMsgId`, `payloadType`) is not stored: these are the `payload` objects.

`tests/ctrader.rs` parses them, so a field rename on the venue's side fails a
test instead of the feed at runtime. The demo venue answers `period` as the
number `9` for H1, and it accepts the request with the name `"H1"`; the light
symbols carry `EURUSD`, not `EUR/USD`, in `symbolName`.

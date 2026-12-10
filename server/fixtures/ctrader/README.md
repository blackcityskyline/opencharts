# cTrader fixtures

Four response payloads captured from the owner's **demo** account on
`wss://demo.ctraderapi.com:5036` (Pepperstone - Europe, `traderLogin` 4292228,
`ctidTraderAccountId` 49856672) while writing 31.2. One file per response:

| file | message |
|---|---|
| `app-auth-res.json` | `2101 ProtoOAApplicationAuthRes` (empty object on success) |
| `account-list-res.json` | `2150 ProtoOAGetAccountListByAccessTokenRes` |
| `account-auth-res.json` | `2103 ProtoOAAccountAuthRes` |
| `error-res.json` | `2142 ProtoOAErrorRes`, from an account list with a token the venue does not know |

The capture tool removed every token-bearing key (`accessToken`,
`refreshToken`, `clientSecret`) and blanked any string that held a credential,
so nothing here is secret and no value has to be rotated. The envelope
(`clientMsgId`, `payloadType`) is not stored: these are the `payload` objects.

`tests/ctrader.rs` parses them, so a field rename on the venue's side fails a
test instead of the feed at runtime.

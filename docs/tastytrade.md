# tastytrade adapter (US stocks and ETFs)

Trading **US stocks and ETFs** at **tastytrade**, over the tastytrade Open API (REST,
`https://api.tastyworks.com`; sandbox `https://api.cert.tastyworks.com`) and the account streamer
(`wss://streamer.tastyworks.com`; sandbox `wss://streamer.cert.tastyworks.com`). Not options,
futures, crypto, short selling, fractional shares, extended hours or complex orders. Sources: the
documentation, API reference and error reference at `developer.tastytrade.com` (read 2026-12-28),
and the community Python SDK `tastyware/tastytrade` for reply shapes. Re-check before relying on a
detail.

| Id | Money | Sign-in |
| --- | --- | --- |
| `tastytrade` | real (`real_money = true`) | OAuth client secret and refresh token of a live login |
| `tastytrade-sandbox` | simulated (`real_money = false`) | the same, from a sandbox user |

**Experimental.** Both descriptors say `experimental = true`.

**Nothing was run against tastytrade, live or sandbox.** The fake in `src/tastytrade/fake.rs` is
*constructed, not observed*: it is written from the documentation. The conformance suite passing
proves that this adapter and that fake agree, not that either agrees with tastytrade.

## Sign-in

The user creates their own OAuth application at `my.tastytrade.com` (scopes `read`, `trade`,
`openid`; two-factor authentication required), then **Create Grant** for a refresh token, which
does not expire and is not rotated. `POST /oauth/token` with the refresh token and client secret
gives a 15-minute access token, kept in memory and replaced a minute before it ends.

tastytrade blocks an address for hours after repeated failed sign-ins, so a refused token request
is not repeated for 15 minutes. Saving the fields again makes a new connection, which asks at once.

**Account.** One connection trades in one account. A login with one open account needs no number;
with several, `account_number` is required: none is guessed.

**Read-only.** An account whose `authority-level` is `read-only`, or is closed or frozen, places
nothing. A grant without the `trade` scope is recognised from the `scope` claim of the access
token; when the token does not say, the permission is reported as unstated.

## What is implemented

| | |
| --- | --- |
| Markets | `GET /instruments/equities/active` (paginated), `GET /instruments/equities/{symbol}`; indices left out |
| Prices | `GET /market-data/by-type` (live only; the sandbox serves none) |
| Balances | cash from `.../balances`; long shares from `.../positions`, less what working sales take |
| Preview | `POST .../orders/dry-run`: tastytrade's own check, fees and warnings |
| Orders | `POST`, `GET`, `DELETE`, `PATCH .../orders` |
| Updates | the account streamer's `Order` messages, then a re-read |
| Fees | commission-free stocks and ETFs |

**Symbols** are tastytrade's and dxFeed's: `AAPL`, `BRK/B`. The market source is `dxfeed`. A
symbol with another shape (`EUR/USD`, `/ES:XCME`, `HSI:HK`) is not read.

## Orders

* Market (day), limit and stop-limit (day or good-till-cancelled). Whole shares.
* A buy is `Buy to Open`; a sale is `Sell to Close` with
  `strict-position-effect-validation`, so that a sale with nothing to close is refused rather than
  turned into a short sale.
* A stop triggers the way the side says: a buy stop on a rise, a sell stop on a fall.
* **Changing an order changes its price only** (`PATCH` takes price, order type and time in
  force). tastytrade cancels and replaces: the order gets a new id and the old one names it in
  `replacing-order-id`. A fill of the old one stops the replacement.

## Outcomes that matter

* tastytrade does **not** deduplicate orders. Each is sent once with our id as
  `external-identifier`. An unknown outcome is settled by searching `.../orders/live` and
  `.../orders` for that id; "not placed" is answered only when both were read to their end.
* A 400, 403 or 422 on a write is a refusal. A 5xx, a dropped reply or a 404 without tastytrade's
  error envelope is unknown.

## Inferred (not documented; check on the first live run)

* The `scope` claim of the access token.
* Which error code a missing order carries (any code in the envelope is taken as tastytrade's).
* `PATCH` answering with the replacement order, and the old order ending `Cancelled`.
* `total-fees` as a cost on both sides.
* The `symbol` spelling of share classes in market data.

## Trying it without an account

```bash
cargo run --example tastytrade_mock --features testing,tastytrade
```

## First live run

1. Sandbox: connect, preview, place a limit order, change its price, cancel it; a market order to
   see a fill on the stream.
2. Live, read only: a grant with `read` alone, to see balances and prices and that orders are
   refused.
3. Live: one share, a limit order far from the market, changed and cancelled.

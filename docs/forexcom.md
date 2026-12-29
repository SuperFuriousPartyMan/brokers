# FOREX.com (`forexcom`), read only

FOREX.com's trading API is StoneX's CIAPI (`https://ciapi.cityindex.com`). The adapter reads a
margin account: margin, open positions, working stop and limit orders, finished ones, and trade
history. It places, changes and cancels nothing.

**Nothing here has been run against the service.** API access needs a live account and an AppKey
StoneX gives out on request. Shapes come from public descriptions, chiefly the unofficial MIT
client [stonepy](https://github.com/aaronmgn/stonepy), which takes them from StoneX's own API
metadata; StoneX's documentation site could not be read. The fake exchange in
`src/forexcom/fake.rs` is constructed from the same descriptions.

## Sign-in

`POST /v2/session` with `UserName`, `Password`, `AppKey`, `AppVersion` and `AppComments` answers a
`Session` token, sent with every read in the `UserName` and `Session` headers. A session that ran
out (HTTP 401, code 4011) is opened again once. A refused sign-in is not repeated.

FOREX.com has **no read-only credential**: the stored password could also trade. The interface says
so.

Two-factor sign-in and a forced password change cannot be completed. No endpoint that finishes a
second factor is documented.

## What is read

| What | Request |
| --- | --- |
| Accounts | `GET /v2/UserAccount/ClientAndTradingAccount` |
| Margin | `GET /TradingAPI/margin/ClientAccountMargin?ClientAccountId=` |
| Positions | `GET /TradingAPI/order/openpositions?TradingAccountId=` |
| Working orders | `GET /TradingAPI/order/activestoplimitorders?TradingAccountId=` |
| Finished orders | `GET /TradingAPI/order/stoplimitorderhistory?TradingAccountId=&maxResults=200` |
| Trades | `GET /TradingAPI/order/tradehistory?TradingAccountId=&maxResults=200` |

Each trading account that is not closed is read. Markets are named by their CIAPI name with
everything but letters and digits written `_` (`EUR/USD` is `EUR_USD`), as the application names
its FOREX.com charts.

The account is polled every ten seconds (positions and working orders); CIAPI's push service is
Lightstreamer, which is not implemented.

## Unverified

* Field names and casing. They are matched in any case, and `Quantity`/`Qauantity`,
  `TradableFunds`/`TradeableFunds` and `CurrencyIsoCode`/`CurrencyISO` are each accepted, as the
  descriptions disagree.
* The open price of a position: `Price`, else `TriggerPrice`.
* Date formats. `/Date(ms)/`, ISO 8601, Unix seconds or milliseconds and `{Seconds, Nanos}` are
  all read.
* The numbers of an order's `Type` are not documented, so a working order is shown with its price
  as "other" unless a position carries it as its `StopOrder` or `LimitOrder`.
* Order state numbers (1 pending, 2 accepted, 3 open, 4 cancelled, 5 rejected, 6 suspended,
  8 yellow card, 9 closed, 10 red card, 11 triggered).
* The size of a spread-betting position is the stake per point as CIAPI sends it.
* Whether signing in here ends a session the same login holds elsewhere.

## Not implemented

* Placing, changing or cancelling orders.
* A position's mark price, profit, margin and liquidation price: CIAPI's position list does not
  carry them, and nothing is worked out here. The account's open profit is in the margin summary.
* History further back than one answer: how `from` pages is not documented.
* Commission: the trade history carries none; the fee of a fill is zero.
* Market rules and quotes, which only placing orders would need.

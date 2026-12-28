//! One authenticated session that reads a futures account.

use std::collections::HashMap;
use std::sync::Arc;

use rust_decimal::Decimal;
use serde::de::DeserializeOwned;
use serde_json::Value;

use super::Environment;
use super::mapping::{fill_from, margin_from, order_from, position_from, spec_from};
use super::wire::{
    BookDto, ContractDto, MarginDto, MarkDto, PositionDto, SwapFillDto, SwapOrderDto,
};
use crate::adapter::{Clock, Connection, Env, Session, StreamHandle, StreamTiming};
use crate::bingx::api::Api;
use crate::bingx::connection::{decode, open_api, read_account_id, read_rights, unreadable};
use crate::bingx::mapping::split_id;
use crate::bingx::stream::{self, Feed};
use crate::bingx::wire::{parse_decimal, parse_ms};
use crate::error::{BrokerError, ErrorKind, Result};
use crate::model::capabilities::Capabilities;
use crate::model::events::EventSink;
use crate::model::orders::{
    CancelResult, EditOutcome, EditPreview, FeeSummary, FillFilter, HistoryFilter, OrderChange,
    OrderPreview, Page, PlacedOrder,
};
use crate::model::position::{MarginSummary, Position, PositionSide};
use crate::model::types::{
    AccountId, AccountKind, AccountRef, Balance, BrokerId, ClientOrderId, LiveFill, LiveOrder,
    OrderDraft, OrderId, Permissions, ProductId, ProductSpec, Quote,
};
use crate::net::Network;
use crate::secret::Credentials;

const BALANCE: &str = "/openApi/swap/v3/user/balance";
const POSITIONS: &str = "/openApi/swap/v2/user/positions";
const COMMISSION: &str = "/openApi/swap/v2/user/commissionRate";
const CONTRACTS: &str = "/openApi/swap/v2/quote/contracts";
const PREMIUM: &str = "/openApi/swap/v2/quote/premiumIndex";
const BOOK: &str = "/openApi/swap/v2/quote/bookTicker";
const ORDER: &str = "/openApi/swap/v2/trade/order";
const OPEN_ORDERS: &str = "/openApi/swap/v2/trade/openOrders";
const DEMO_ASSET: &str = "VST";
const ALL_ORDERS: &str = "/openApi/swap/v2/trade/allOrders";
const FILL_HISTORY: &str = "/openApi/swap/v2/trade/fillHistory";

/// The widest span BingX lists finished orders over in one request.
const WEEK_MS: i64 = 7 * 24 * 60 * 60 * 1000;
/// How many weeks back the history goes before it says there is no more.
const HISTORY_WEEKS: i64 = 12;
/// The most rows BingX returns of finished orders or fills at once.
const MAX_ROWS: usize = 1000;
const MAX_FILLS: u32 = 1000;
/// Sorts after every fill id: a page marker with it takes in all fills of its millisecond.
const LAST_ID: &str = "\u{10FFFF}";
const DEFAULT_FILLS: u32 = 100;

const NOT_OFFERED: &str = "Futures orders are not placed from here. This connection only reads.";

/// The part of `start..end` that one answer holds in full. `read` lists from a start and says
/// whether the answer was as long as answers get, so rows may be missing from it. Which rows
/// BingX leaves out differs by list (its fill history keeps the oldest), so none is trusted: the
/// window is narrowed to its newer half until nothing is left out.
fn whole<T>(
    mut start: i64,
    end: i64,
    mut read: impl FnMut(i64) -> Result<(Vec<T>, bool)>,
) -> Result<(i64, Vec<T>)> {
    loop {
        let (list, full) = read(start)?;
        if !full || end.saturating_sub(start) <= 1 {
            return Ok((start, list));
        }
        start += (end - start) / 2;
    }
}

fn not_offered() -> BrokerError {
    BrokerError::unsupported(NOT_OFFERED)
}

/// The rows of a list answer: BingX's reference shows some lists as the `data` itself and some
/// under a name. An answer with neither is not an empty list.
fn rows<T: DeserializeOwned>(data: Value, name: &str, what: &str) -> Result<Vec<T>> {
    let list = match data {
        Value::Array(_) => data,
        Value::Object(mut map) => match map.remove(name) {
            Some(Value::Null) => return Ok(Vec::new()),
            Some(list @ Value::Array(_)) => list,
            _ => return Err(unreadable(what)),
        },
        _ => return Err(unreadable(what)),
    };
    decode(list, what)
}

pub struct PerpConnection {
    api: Arc<Api>,
    broker: BrokerId,
    session: Session,
    clock: Arc<dyn Clock>,
    ws_url: String,
    timing: StreamTiming,
    network: Arc<dyn Network>,
    currencies: &'static [&'static str],
}

impl PerpConnection {
    /// Checks the key and reads what it may do. Reads only.
    pub(super) fn open(
        environment: Environment,
        credentials: &Credentials,
        env: &Env,
    ) -> Result<Self> {
        let descriptor = environment.descriptor;
        if !descriptor.missing_fields(credentials).is_empty() {
            return Err(BrokerError::new(
                ErrorKind::Invalid,
                "Enter the API key and the secret key.",
            ));
        }
        let api = open_api(
            credentials,
            env,
            env.base_url().unwrap_or(environment.base_url),
            env.request_gap(descriptor.min_request_gap_ms),
        );
        let id = read_account_id(&api)?;
        // Read once here, so a key that may not see the futures account is refused now and not on
        // the first sync.
        rows::<MarginDto>(api.read(BALANCE, &[])?, "balance", "the margin balance")?;

        let rights = read_rights(&api)?;
        let session = Session {
            permissions: Permissions {
                can_view: true,
                can_trade: rights.can_trade_futures,
                trade_unstated: !rights.stated,
                can_transfer: rights.can_transfer,
            },
            accounts: vec![AccountRef {
                id: AccountId::new(id),
                label: environment.account_label.to_owned(),
                kind: AccountKind::Derivatives,
            }],
        };
        Ok(Self {
            api,
            broker: descriptor.id,
            session,
            clock: Arc::clone(&env.clock),
            ws_url: env.ws_url().unwrap_or(environment.ws_url).to_owned(),
            timing: env.stream_timing,
            network: Arc::clone(env.network()),
            currencies: environment.currencies,
        })
    }

    fn account_id(&self) -> AccountId {
        self.session
            .accounts
            .first()
            .map(|a| a.id.clone())
            .unwrap_or_default()
    }

    /// The mark price of every contract. Public, and worth no error: a position without it shows
    /// no mark.
    fn marks(&self) -> HashMap<String, Decimal> {
        let Ok(data) = self.api.read(PREMIUM, &[]) else {
            return HashMap::new();
        };
        let list: Vec<MarkDto> = serde_json::from_value(data).unwrap_or_default();
        list.into_iter()
            .filter_map(|row| Some((row.symbol, parse_decimal(&row.mark_price)?)))
            .collect()
    }

    fn contracts(&self, symbol: Option<&str>) -> Result<Vec<ProductSpec>> {
        let now = self.clock.now_ms();
        let query: Vec<(&str, &str)> = symbol.map(|s| ("symbol", s)).into_iter().collect();
        let list: Vec<ContractDto> = rows(
            self.api.read(CONTRACTS, &query)?,
            "contracts",
            "the market list",
        )?;
        Ok(list.iter().filter_map(|dto| spec_from(dto, now)).collect())
    }

    /// Every order of a list. One that cannot be read fails the list: left out, a resting stop
    /// would look cancelled.
    fn orders(&self, path: &str, query: &[(&str, &str)]) -> Result<Vec<LiveOrder>> {
        let list: Vec<SwapOrderDto> = rows(self.api.read(path, query)?, "orders", "the orders")?;
        list.iter()
            .map(|dto| order_from(dto).ok_or_else(|| unreadable("an order")))
            .collect()
    }
}

impl Connection for PerpConnection {
    fn broker(&self) -> BrokerId {
        self.broker
    }

    fn session(&self) -> &Session {
        &self.session
    }

    /// A futures account holds margin, not assets: see [`Connection::margin`].
    fn balances(&self) -> Result<Vec<Balance>> {
        Ok(Vec::new())
    }

    fn margin(&self) -> Result<Vec<MarginSummary>> {
        let list: Vec<MarginDto> = rows(
            self.api.read(BALANCE, &[])?,
            "balance",
            "the margin balance",
        )?;
        let account = self.account_id();
        Ok(list
            .iter()
            .filter_map(|dto| margin_from(dto, &account))
            .collect())
    }

    fn positions(&self) -> Result<Vec<Position>> {
        let list: Vec<PositionDto> =
            rows(self.api.read(POSITIONS, &[])?, "positions", "the positions")?;
        // The position list states a mark of its own; the public one is for rows without.
        let marks = if list.iter().all(|dto| !dto.mark_price.is_empty()) {
            HashMap::new()
        } else {
            self.marks()
        };
        let account = self.account_id();
        // The demo settles every market in its own money, whatever the market's name says.
        let settles_in = match self.currencies {
            [only] => Some(*only),
            _ => None,
        };
        let mut positions = Vec::new();
        for dto in &list {
            let position = position_from(dto, &account, &marks, settles_in)
                .map_err(|()| unreadable("a position"))?;
            positions.extend(position);
        }
        // BingX states no order for the list, and rows that trade places between reads would be
        // hard to follow.
        positions.sort_by(|a, b| {
            (&a.product, a.side == PositionSide::Short)
                .cmp(&(&b.product, b.side == PositionSide::Short))
        });
        Ok(positions)
    }

    fn products(&self) -> Result<Vec<ProductSpec>> {
        self.contracts(None)
    }

    fn product(&self, id: &ProductId) -> Result<ProductSpec> {
        self.contracts(Some(id.as_str()))?
            .into_iter()
            .find(|spec| &spec.id == id)
            .ok_or_else(|| {
                BrokerError::new(
                    ErrorKind::Unsupported,
                    format!(
                        "{id} is not a perpetual contract that BingX lists with all its rules."
                    ),
                )
            })
    }

    fn quote(&self, id: &ProductId) -> Result<Quote> {
        let none = || BrokerError::new(ErrorKind::NotFound, "There are no prices for that market.");
        let data = self.api.read(BOOK, &[("symbol", id.as_str())])?;
        let data = match data.get("book_ticker") {
            Some(inner) => inner.clone(),
            None => data,
        };
        let book = match data {
            Value::Array(list) => list
                .into_iter()
                .find(|row| row.get("symbol").and_then(Value::as_str) == Some(id.as_str()))
                .ok_or_else(none)?,
            other => other,
        };
        let book: BookDto = decode(book, "the prices")?;
        let price = |text: &str| parse_decimal(text).filter(|v| *v > Decimal::ZERO);
        let (bid, ask) = (price(&book.bid_price), price(&book.ask_price));
        if book.symbol != id.as_str() || (bid.is_none() && ask.is_none()) {
            return Err(none());
        }
        let time = parse_ms(&book.time);
        Ok(Quote {
            bid,
            ask,
            last: None,
            time_ms: if time > 0 { time } else { self.clock.now_ms() },
        })
    }

    fn capabilities(&self, _spec: &ProductSpec) -> Capabilities {
        Capabilities::blocked(NOT_OFFERED)
    }

    fn preview(&self, _draft: &OrderDraft) -> Result<OrderPreview> {
        Err(not_offered())
    }

    fn place(&self, _draft: &OrderDraft, _client_id: &ClientOrderId) -> Result<PlacedOrder> {
        Err(not_offered())
    }

    fn cancel(&self, _orders: &[OrderId]) -> Result<Vec<CancelResult>> {
        Err(not_offered())
    }

    fn preview_edit(&self, _order: &LiveOrder, _change: &OrderChange) -> Result<EditPreview> {
        Err(not_offered())
    }

    fn amend(&self, _order: &LiveOrder, _change: &OrderChange) -> Result<EditOutcome> {
        Err(not_offered())
    }

    fn order(&self, id: &OrderId) -> Result<LiveOrder> {
        let missing = || BrokerError::new(ErrorKind::NotFound, "BingX has no such order.");
        let (symbol, number) = split_id(id.as_str()).ok_or_else(missing)?;
        let data = self
            .api
            .read(ORDER, &[("symbol", symbol), ("orderId", number)])?;
        let data = match data.get("order") {
            Some(inner) => inner.clone(),
            None => data,
        };
        order_from(&decode::<SwapOrderDto>(data, "the order")?)
            .ok_or_else(|| unreadable("the order"))
    }

    fn open_orders(&self) -> Result<Vec<LiveOrder>> {
        self.orders(OPEN_ORDERS, &[])
    }

    /// Finished orders, a week at a time, newest first: BingX lists no wider span. The cursor is
    /// where the next older week ends.
    fn order_history(
        &self,
        filter: &HistoryFilter,
        cursor: Option<&str>,
    ) -> Result<Page<LiveOrder>> {
        let now = self.clock.now_ms();
        let newest = filter.end_ms.unwrap_or(now).min(now);
        let oldest = filter
            .start_ms
            .unwrap_or(0)
            .max(newest - HISTORY_WEEKS * WEEK_MS);
        let mut end = match cursor.filter(|c| !c.is_empty()) {
            Some(text) => text.parse::<i64>().map_err(|_| {
                BrokerError::invalid("That page marker does not belong to this list of orders.")
            })?,
            None => newest,
        };
        while end >= oldest {
            let week = (end - WEEK_MS + 1).max(oldest);
            let to = end.to_string();
            let (start, listed) = whole(week, end, |start| {
                let from = start.to_string();
                let mut query = vec![
                    ("startTime", from.as_str()),
                    ("endTime", to.as_str()),
                    ("limit", "1000"),
                ];
                if let Some(product) = &filter.product {
                    query.push(("symbol", product.as_str()));
                }
                let listed = self.orders(ALL_ORDERS, &query)?;
                let full = listed.len() >= MAX_ROWS;
                Ok((listed, full))
            })?;
            let mut items: Vec<LiveOrder> = listed
                .into_iter()
                .filter(|order| order.status.is_terminal())
                .filter(|order| {
                    filter.statuses.is_empty() || filter.statuses.contains(&order.status)
                })
                .collect();
            end = start - 1;
            if !items.is_empty() {
                items.sort_by_key(|order| std::cmp::Reverse(order.created_ms));
                return Ok(Page {
                    items,
                    next_cursor: (end >= oldest).then(|| end.to_string()),
                });
            }
        }
        Ok(Page {
            items: Vec::new(),
            next_cursor: None,
        })
    }

    /// The fills of the last seven days, newest first, which is as far back as this list goes.
    fn fills(&self, filter: &FillFilter, cursor: Option<&str>) -> Result<Page<LiveFill>> {
        let limit = match filter.limit {
            0 => DEFAULT_FILLS,
            n => n.min(MAX_FILLS),
        };
        let order = filter.order.as_ref().and_then(|id| split_id(id.as_str()));
        if filter.order.is_some() && order.is_none() {
            return Ok(Page {
                items: Vec::new(),
                next_cursor: None,
            });
        }
        // Where the last page ended: the time of its oldest fill and that fill's id, since several
        // fills can share a millisecond.
        let after = match cursor.filter(|c| !c.is_empty()) {
            Some(text) => Some(
                text.split_once('/')
                    .and_then(|(time, id)| Some((time.parse::<i64>().ok()?, id.to_owned())))
                    .ok_or_else(|| {
                        BrokerError::invalid(
                            "That page marker does not belong to this list of fills.",
                        )
                    })?,
            ),
            None => None,
        };
        // A linear contract settles in its quote asset; the demo's all settle in its own. BingX
        // lists one settlement asset at a time and takes USDT when none is named.
        let symbol = order
            .map(|(symbol, _)| symbol)
            .or_else(|| filter.product.as_ref().map(ProductId::as_str));
        let quote = symbol.and_then(|s| s.rsplit_once('-')).map(|(_, q)| q);
        let currencies: Vec<&str> = match quote {
            Some(quote) if self.currencies.contains(&quote) => vec![quote],
            _ => self.currencies.to_vec(),
        };
        // BingX leaves out the start of a window itself, and keeps a week of this list.
        let now = self.clock.now_ms();
        let floor = filter
            .start_ms
            .map_or(0, |ms| ms.saturating_sub(1))
            .max(now - WEEK_MS);
        let mut end = after.as_ref().map(|(time, _)| *time).or(filter.end_ms);
        let size = MAX_FILLS.to_string();
        loop {
            if end.is_some_and(|end| end <= floor) {
                return Ok(Page {
                    items: Vec::new(),
                    next_cursor: None,
                });
            }
            let finish = end.map(|ms| ms.to_string());
            let (start, list) = whole(floor, end.unwrap_or(now), |start| {
                let begin = start.to_string();
                let mut all = Vec::new();
                let mut full = false;
                for currency in &currencies {
                    let mut query = vec![
                        ("startTs", begin.as_str()),
                        ("pageIndex", "1"),
                        ("pageSize", size.as_str()),
                    ];
                    // BingX names only USDT and USDC here: the demo host is asked for none.
                    if *currency != DEMO_ASSET {
                        query.push(("currency", *currency));
                    }
                    if let Some(symbol) = symbol {
                        query.push(("symbol", symbol));
                    }
                    if let Some((_, number)) = &order {
                        query.push(("orderId", number));
                    }
                    if let Some(finish) = &finish {
                        query.push(("endTs", finish));
                    }
                    let list: Vec<SwapFillDto> = rows(
                        self.api.read(FILL_HISTORY, &query)?,
                        "fill_history_orders",
                        "the trades",
                    )?;
                    full |= list.len() >= MAX_ROWS;
                    all.extend(list);
                }
                Ok((all, full))
            })?;
            let mut items: Vec<LiveFill> = list.iter().filter_map(fill_from).collect();
            // One odd row is left out. None readable means the shape is not what is expected,
            // which must not look like an account that never traded.
            if items.is_empty() && !list.is_empty() {
                return Err(unreadable("the trades"));
            }
            items.sort_by(|a, b| (b.time_ms, &b.id).cmp(&(a.time_ms, &a.id)));
            if let Some((time, id)) = &after {
                items.retain(|fill| (fill.time_ms, &fill.id) < (*time, id));
            }
            let next_cursor = if items.len() > limit as usize {
                items.truncate(limit as usize);
                items
                    .last()
                    .map(|fill| format!("{}/{}", fill.time_ms, fill.id))
            } else if start > floor {
                if items.is_empty() {
                    end = Some(start);
                    continue;
                }
                Some(format!("{start}/{LAST_ID}"))
            } else {
                None
            };
            return Ok(Page { items, next_cursor });
        }
    }

    fn find_by_client_id(
        &self,
        _client_id: &ClientOrderId,
        _since_ms: i64,
    ) -> Result<Option<LiveOrder>> {
        // Nothing is sent from here, so there is nothing to look for. "Not found" would settle a
        // record as never placed, so it is not said.
        Err(not_offered())
    }

    fn fee_summary(&self) -> Result<FeeSummary> {
        let data = self.api.read(COMMISSION, &[])?;
        let rates = data.get("commission").unwrap_or(&data);
        let rate = |name: &str| {
            rates.get(name).and_then(|value| match value {
                Value::String(text) => parse_decimal(text),
                other => parse_decimal(&other.to_string()),
            })
        };
        Ok(FeeSummary {
            tier: String::new(),
            maker_rate: rate("makerCommissionRate"),
            taker_rate: rate("takerCommissionRate"),
        })
    }

    fn open_stream(&self, sink: Arc<dyn EventSink>) -> Result<StreamHandle> {
        Ok(stream::spawn(
            stream::Config {
                url: self.ws_url.clone(),
                api: Arc::clone(&self.api),
                timing: self.timing,
                network: Arc::clone(&self.network),
                keepalive: stream::keepalive_for(self.timing),
                feed: Feed::Swap,
            },
            sink,
        ))
    }
}

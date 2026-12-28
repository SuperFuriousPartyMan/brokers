//! BingX USDT-M perpetual futures, **read only**: margin, open positions, orders and fills. No
//! order is placed, changed or cancelled through it.
//!
//! Two venues on one adapter: the real account, and BingX's demo (VST) account on a host of its
//! own. The demo has **no key of its own**: the same key works on both, so which host a venue
//! talks to is fixed here and is never a setting.

mod connection;
mod descriptor;
#[cfg(any(test, feature = "testing"))]
pub mod fake;
mod mapping;
mod wire;

use crate::adapter::{Broker, Connection, Descriptor, Env, MarketRef, ProductResolution};
use crate::error::Result;
use crate::model::types::ProductId;
use crate::secret::Credentials;

pub use connection::PerpConnection;
pub use descriptor::{DEMO_DESCRIPTOR, DEMO_ID, DESCRIPTOR, ID};

/// Which of the two accounts a venue reads.
#[derive(Clone, Copy, Debug)]
struct Environment {
    base_url: &'static str,
    ws_url: &'static str,
    descriptor: &'static Descriptor,
    account_label: &'static str,
    /// The assets its contracts settle in.
    currencies: &'static [&'static str],
}

const REAL: Environment = Environment {
    base_url: "https://open-api.bingx.com",
    ws_url: "wss://open-api-swap.bingx.com/swap-market",
    descriptor: &DESCRIPTOR,
    account_label: "Futures account",
    currencies: &["USDT", "USDC"],
};

const DEMO: Environment = Environment {
    base_url: "https://open-api-vst.bingx.com",
    ws_url: "wss://vst-open-api-ws.bingx.com/swap-market",
    descriptor: &DEMO_DESCRIPTOR,
    account_label: "Demo futures account",
    currencies: &["VST"],
};

/// The product a chart's perpetual is: `BTCUSDT.P` is `BTC-USDT`. A spot symbol is not read as
/// one.
fn resolve(market: &MarketRef) -> ProductResolution {
    let expected = DESCRIPTOR.market_source;
    if !market.source.eq_ignore_ascii_case(expected) {
        return ProductResolution::OtherSource { expected };
    }
    let symbol = market.symbol.trim();
    let perpetual = symbol
        .strip_suffix(".P")
        .or_else(|| symbol.strip_suffix(".p"));
    match perpetual.and_then(super::mapping::symbol_of) {
        Some(symbol) => ProductResolution::Market(ProductId::new(symbol)),
        None => ProductResolution::Unrecognised,
    }
}

fn connect(
    environment: Environment,
    credentials: &Credentials,
    env: &Env,
) -> Result<Box<dyn Connection>> {
    PerpConnection::open(environment, credentials, env).map(|c| Box::new(c) as Box<dyn Connection>)
}

pub struct BingxPerp;

impl Broker for BingxPerp {
    fn descriptor(&self) -> &'static Descriptor {
        &DESCRIPTOR
    }

    fn resolve_market(&self, market: &MarketRef) -> ProductResolution {
        resolve(market)
    }

    fn connect(&self, credentials: &Credentials, env: &Env) -> Result<Box<dyn Connection>> {
        connect(REAL, credentials, env)
    }
}

pub struct BingxPerpDemo;

impl Broker for BingxPerpDemo {
    fn descriptor(&self) -> &'static Descriptor {
        &DEMO_DESCRIPTOR
    }

    fn resolve_market(&self, market: &MarketRef) -> ProductResolution {
        resolve(market)
    }

    fn connect(&self, credentials: &Credentials, env: &Env) -> Result<Box<dyn Connection>> {
        connect(DEMO, credentials, env)
    }
}

#[cfg(test)]
mod tests;

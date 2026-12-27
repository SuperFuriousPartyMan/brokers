//! What the interface needs to know about the two futures venues.

use crate::adapter::{AccountModel, ClientIdRules, Descriptor};
use crate::model::types::BrokerId;

pub const ID: BrokerId = BrokerId::new("bingx-perp");
pub const DEMO_ID: BrokerId = BrokerId::new("bingx-perp-demo");

pub static DESCRIPTOR: Descriptor = Descriptor {
    id: ID,
    display_name: "BingX Futures",
    credential_fields: crate::bingx::DESCRIPTOR.credential_fields,
    setup_steps: &[
        "Sign in to bingx.com and open the API management page of your account (Account > API management).",
        "Create a new API key. BingX makes a new key read-only, and that is what DegenView needs: it only reads your futures account.",
        "Leave trading, withdrawals and every transfer permission off. If BingX then refuses to show your futures account, enable perpetual futures trading for the key: BingX may require it even to read. DegenView still sends no order.",
        "Restrict the key to this computer's public IP address. BingX then refuses the key from anywhere else.",
        "Copy the API key and the secret key (shown once) into the fields below.",
    ],
    permission_note: "DegenView only reads this account. Withdrawal and transfer permissions are never needed.",
    docs_url: "https://developers.bingx.com/api-docs",
    // Nothing is sent, so no id is ever made. BingX's own limit, for when something is.
    client_id: ClientIdRules {
        max_len: 36,
        idempotent: false,
    },
    market_source: "bingx",
    account_model: AccountModel::Flat,
    real_money: true,
    experimental: true,
    us_only: false,
    positions: true,
    read_only: true,
    // Account reads are limited to a few a second each; a blocked endpoint stays blocked for 300
    // seconds.
    min_request_gap_ms: 250,
};

pub static DEMO_DESCRIPTOR: Descriptor = Descriptor {
    id: DEMO_ID,
    display_name: "BingX Futures Demo",
    setup_steps: &[
        "Sign in to bingx.com and open the API management page of your account (Account > API management).",
        "Create a new API key, preferably on a sub-account: BingX uses the same key for its demo and for real trading.",
        "Enable reading and perpetual futures trading, which BingX asks for on its demo. Leave withdrawals and every transfer permission off. DegenView only reads your demo account.",
        "Restrict the key to this computer's public IP address. BingX then refuses the key from anywhere else.",
        "Copy the API key and the secret key (shown once) into the fields below.",
    ],
    permission_note: "DegenView only reads the demo account. The same key also reaches your real account and may trade there, so restrict it to your IP address and keep it private.",
    real_money: false,
    ..DESCRIPTOR
};

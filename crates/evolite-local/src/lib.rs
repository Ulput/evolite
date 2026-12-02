//! The files of a wallet's folder: the vault, the list of wallets, what the wallet did, the
//! person's notes and the small JSON files beside the store. Nothing here talks to the chain.

#![forbid(unsafe_code)]
// TECH-quality-stage1: a panic in the core is a lost operation — no unwrap/expect outside tests
// (clippy.toml allows them there); each kept one says why it cannot fail.
#![warn(clippy::unwrap_used, clippy::expect_used)]

#[macro_use]
extern crate evolite_common;

mod contacts;
mod history;
pub mod node;
pub mod rates;
mod secrets;
mod tokens;
pub mod update;
mod wallet;

pub use contacts::{
    address_book, connected_apps, contact_addresses, contact_names, hidden_requests, resend_debt,
};
pub use history::{
    core_balance, journal, mempool, name_requests, nft_series, pending, pool_fees, pool_history,
};
pub use secrets::{attempts, backup, notes, security, vault};
pub use tokens::wallet_tokens;
pub use wallet::{folders, json_file, wallets};

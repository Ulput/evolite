//! The Core chain: the SPV client and its wallet, how far the sync has come, and the blocks
//! the wallet has seen.

pub mod chain;
pub mod contact_scans;
pub mod mined;
pub mod provider;
pub mod sync;
pub mod turn;

// PV15: BUG-257's DGW test is in the dash-spv copy now, an internal test
// (`vendor/rust-dashcore/dash-spv/src/validation/dgw_tests.rs`): `dash_spv::validation` is
// private in 0.46.

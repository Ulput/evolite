//! Registered under spv::chain so the existing test-only list input stays private.
use super::Chain;
use platform_wallet::masternode::MasternodeListSummary;

pub(crate) fn supply(chain: &Chain, rows: Vec<MasternodeListSummary>) {
    chain.set_test_masternode_list(rows);
}

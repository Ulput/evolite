use crate::Error;
use dashcore::Network;

// Core consensus/amount.h:15,26-27.
pub const COIN: u64 = 100_000_000;
pub const MAX_MONEY: u64 = 21_000_000 * COIN;
// Core governance/object.h:90 and governance/governance.cpp:38.
pub const UPDATE_MIN: i64 = 3_600;
pub const MAX_FUTURE_DEVIATION: i64 = 3_600;
// Core governance/object.cpp:33 and governance/common.h:37.
pub const MAX_PROPOSAL_BYTES: usize = 512;
pub const MAX_SIGNATURE_BYTES: usize = 96;
// A local resource bound on trigger data. Proposal data has the smaller Core limit.
pub const MAX_OBJECT_BYTES: usize = 16 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct GovernanceParams {
    pub network: Network,
    pub superblock_start_height: u32,
    pub superblock_cycle: u32,
    pub maturity_window: u32,
    pub min_quorum: u32,
    pub filter_elements: u32,
    pub proposal_fee: u64,
    pub fee_confirmations: u32,
    pub min_relay_confirmations: u32,
    pub update_min: i64,
    pub fulfill_request_expire: i64,
    pub orphan_ttl: i64,
    pub max_inv: usize,
    pub max_getdata: usize,
    pub max_object_bytes: usize,
    pub max_signature_bytes: usize,
    pub evonode_weight: u32,
}

/// Core chainparams.cpp:171-176,383-388,569-574,812-817 and request expiry
/// at 302,508,703,909. Default chains only. Custom dev/regtest overrides
/// cannot be inferred from a network identifier.
pub fn params(network: Network) -> Result<GovernanceParams, Error> {
    let (start, cycle, window, quorum, elements, expiry) = match network {
        Network::Mainnet => (614_820, 16_616, 1_662, 10, 20_000, 3_600),
        Network::Testnet | Network::Devnet => (4_200, 24, 8, 1, 500, 300),
        Network::Regtest => (1_500, 20, 10, 1, 100, 300),
    };
    Ok(GovernanceParams {
        network,
        superblock_start_height: start,
        superblock_cycle: cycle,
        maturity_window: window,
        min_quorum: quorum,
        filter_elements: elements,
        // Core governance/object.h:87-90.
        proposal_fee: COIN,
        fee_confirmations: 6,
        min_relay_confirmations: 1,
        update_min: UPDATE_MIN,
        fulfill_request_expire: expiry,
        // Core governance/governance.cpp:37.
        orphan_ttl: 600,
        // Core net.h:76 and net_processing.cpp:115.
        max_inv: 50_000,
        max_getdata: 1_000,
        max_object_bytes: MAX_OBJECT_BYTES,
        max_signature_bytes: MAX_SIGNATURE_BYTES,
        evonode_weight: voting_weight(true),
    })
}

/// Core evo/dmn_types.h, governance/object.cpp.
pub const fn voting_weight(is_evonode: bool) -> u32 {
    if is_evonode { 4 } else { 1 }
}

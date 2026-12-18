//! DIP-0035: the share table of a shared registration checked as Dash Core v24
//! checks it before anything else (`IsShareListTriviallyValid`, `src/evo/providertx.cpp:98`, with
//! `AreShareAmountsValid` `:80` and `IsEarlyPenaltyValid` `:64`). The wallet checks an offer the
//! same way before showing its terms: a table Core refuses is refused here, with Core's reason,
//! and nothing is signed. The order of the checks is Core's, so the first reason is the one Core
//! gives.

use key_wallet::dashcore::blockdata::transaction::special_transaction::provider_registration::{
    CollateralShare, ProviderMasternodeType, ProviderRegistrationPayload, SharedCollateral,
};
use key_wallet::dashcore::{PubkeyHash, Script};
use std::collections::BTreeSet;

/// Duffs in one DASH.
const COIN: i64 = 100_000_000;
/// `CProRegTx::MIN_SHARES`, `MAX_SHARES` (`src/evo/providertx.h:142–143`).
pub const MIN_SHARES: usize = 2;
pub const MAX_SHARES: usize = 8;
/// `CCollateralShare::MIN_AMOUNT` (`providertx.h:58`).
pub const MIN_SHARE: i64 = 100 * COIN;
/// `CProRegTx::MAX_EARLY_PERIOD_BLOCKS` (`providertx.h:147`): about two years of blocks.
pub const MAX_EARLY_PERIOD_BLOCKS: u32 = 420_480;
/// A regular masternode's collateral (`dmn_types::Regular.collat_amount`); shared evonodes are
/// not taken (Regular only).
pub const REGULAR_COLLATERAL: i64 = 1_000 * COIN;

/// Why Core refuses a share table: [`Refusal::reason`] is Core's reject reason.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    Count,
    Amount,
    AmountSum,
    EarlyPeriod,
    KeyNull,
    DupKey,
    DupRefund,
    Payee,
    PayeeReuse,
    Penalty,
}

impl Refusal {
    /// Core's reject reason, word for word.
    pub fn reason(self) -> &'static str {
        match self {
            Refusal::Count => "bad-protx-shares-count",
            Refusal::Amount => "bad-protx-shares-amount",
            Refusal::AmountSum => "bad-protx-shares-amount-sum",
            Refusal::EarlyPeriod => "bad-protx-shares-early-period",
            Refusal::KeyNull => "bad-protx-shares-key-null",
            Refusal::DupKey => "bad-protx-shares-dup-key",
            Refusal::DupRefund => "bad-protx-shares-dup-refund",
            Refusal::Payee => "bad-protx-shares-payee",
            Refusal::PayeeReuse => "bad-protx-shares-payee-reuse",
            Refusal::Penalty => "bad-protx-shares-penalty",
        }
    }
}

impl From<Refusal> for evolite_api::SharedSharesProblem {
    fn from(refusal: Refusal) -> Self {
        use evolite_api::SharedSharesProblem as Problem;
        match refusal {
            Refusal::Count => Problem::Count,
            Refusal::Amount => Problem::Amount,
            Refusal::AmountSum => Problem::AmountSum,
            Refusal::EarlyPeriod => Problem::EarlyPeriod,
            Refusal::KeyNull => Problem::KeyNull,
            Refusal::DupKey => Problem::DupKey,
            Refusal::DupRefund => Problem::DupRefund,
            Refusal::Payee => Problem::Payee,
            Refusal::PayeeReuse => Problem::PayeeReuse,
            Refusal::Penalty => Problem::Penalty,
        }
    }
}

impl From<RegRefusal> for evolite_api::SharedRegistrationProblem {
    fn from(refusal: RegRefusal) -> Self {
        use evolite_api::SharedRegistrationProblem as Problem;
        match refusal {
            RegRefusal::Version => Problem::Version,
            RegRefusal::NotRegular => Problem::NotRegular,
            RegRefusal::Mode => Problem::Mode,
            RegRefusal::NotShared => Problem::NotShared,
            RegRefusal::External => Problem::ExternalCollateral,
            RegRefusal::OwnerKey => Problem::OwnerKey,
            RegRefusal::Payouts => Problem::Payouts,
            RegRefusal::KeyNull => Problem::KeyNull,
            RegRefusal::Shares(refusal) => Problem::Shares(refusal.into()),
        }
    }
}

impl From<RegRefusal> for evolite_api::SharedError {
    fn from(refusal: RegRefusal) -> Self {
        evolite_api::SharedError::RegistrationInvalid(refusal.into())
    }
}

impl From<Refusal> for evolite_api::SharedError {
    fn from(refusal: Refusal) -> Self {
        evolite_api::SharedError::RegistrationInvalid(
            evolite_api::SharedRegistrationProblem::Shares(refusal.into()),
        )
    }
}

/// `AreShareAmountsValid`: 2–8 shares, each from 100 DASH to the collateral, summing to it.
fn amounts_valid(shares: &[CollateralShare], collateral: i64) -> Result<(), Refusal> {
    if !(MIN_SHARES..=MAX_SHARES).contains(&shares.len()) {
        return Err(Refusal::Count);
    }
    // Each bounded by the collateral first: the sum cannot overflow.
    if shares
        .iter()
        .any(|s| s.amount < MIN_SHARE || s.amount > collateral)
    {
        return Err(Refusal::Amount);
    }
    if shares.iter().map(|s| s.amount).sum::<i64>() != collateral {
        return Err(Refusal::AmountSum);
    }
    Ok(())
}

/// `IsEarlyPenaltyValid`: the penalty below the smallest share, and none without an early
/// period (it would still cap what a stolen owner key could take).
fn penalty_valid(early_period_blocks: u32, penalty: i64, smallest: i64) -> Result<(), Refusal> {
    if penalty < 0 || penalty >= smallest || (early_period_blocks == 0 && penalty != 0) {
        return Err(Refusal::Penalty);
    }
    Ok(())
}

/// The key hash a P2PKH script pays, if it is one.
fn pays_key(script: &Script) -> Option<PubkeyHash> {
    script
        .p2pkh_public_key_hash_bytes()
        .and_then(|b| PubkeyHash::from_slice(b).ok())
}

/// `IsShareListTriviallyValid` for a regular masternode with voting key `voting`.
pub fn check_shares(terms: &SharedCollateral, voting: &PubkeyHash) -> Result<(), Refusal> {
    let shares = &terms.shares;
    amounts_valid(shares, REGULAR_COLLATERAL)?;
    if terms.early_period_blocks > MAX_EARLY_PERIOD_BLOCKS {
        return Err(Refusal::EarlyPeriod);
    }
    let owners: BTreeSet<PubkeyHash> = shares.iter().map(|s| s.owner_key_hash).collect();
    let mut seen_owners = BTreeSet::new();
    let mut seen_refunds = BTreeSet::new();
    for share in shares {
        if share.owner_key_hash == PubkeyHash::all_zeros() {
            return Err(Refusal::KeyNull);
        }
        if !seen_owners.insert(share.owner_key_hash) {
            return Err(Refusal::DupKey);
        }
        if !seen_refunds.insert(share.script_refund.clone()) {
            return Err(Refusal::DupRefund);
        }
        // An empty reward script means «the refund script».
        let reward = (!share.script_reward.is_empty()).then_some(&share.script_reward);
        for script in std::iter::once(&share.script_refund).chain(reward) {
            // Core: P2PKH or P2SH only. Both always give a destination, so Core's
            // `bad-protx-shares-payee-dest` cannot follow here.
            if !(script.is_p2pkh() || script.is_p2sh()) {
                return Err(Refusal::Payee);
            }
            if pays_key(script).is_some_and(|key| key == *voting || owners.contains(&key)) {
                return Err(Refusal::PayeeReuse);
            }
        }
    }
    let smallest = shares.iter().map(|s| s.amount).min().unwrap_or_default(); // default-ok: amounts_valid passed: 2 shares at least
    penalty_valid(terms.early_period_blocks, terms.early_penalty, smallest)
}

/// `SplitAmountByShares` (`src/evo/providertx_util.cpp:97`): `total` split by the share amounts —
/// how the network splits a reward or an early-exit bonus. Every share but the last gets
/// `floor(total * amount / sum)` (a 128-bit product: a reward times a 1000 DASH share overflows
/// 64 bits), the last the remainder, so the split always sums to `total`.
pub fn split_by_shares(total: i64, shares: &[CollateralShare]) -> Vec<i64> {
    let sum: i128 = shares.iter().map(|s| i128::from(s.amount)).sum();
    let mut paid = 0i64;
    shares
        .iter()
        .enumerate()
        .map(|(i, share)| {
            let part = if i + 1 == shares.len() || sum == 0 {
                total - paid
            } else {
                // Below `total`: the share is part of the sum.
                (i128::from(total) * i128::from(share.amount) / sum) as i64
            };
            paid += part;
            part
        })
        .collect()
}

/// The ProRegTx payload version that carries a share table (`ProTxVersion::ExtAddr`).
pub const SHARED_PAYLOAD_VERSION: u16 = 3;

/// Why an offered registration is not one the wallet joins: Core's shape rules
/// (`CProRegTx::IsTriviallyValid`, `src/evo/providertx.cpp:315`), the share table's, or one of
/// evolite's own (`NotShared`, `NotRegular`: evolite joins regular shared masternodes only).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegRefusal {
    Version,
    NotRegular,
    Mode,
    NotShared,
    External,
    OwnerKey,
    Payouts,
    KeyNull,
    Shares(Refusal),
}

impl RegRefusal {
    /// Core's reject reason; evolite's own start with `evolite-`.
    pub fn reason(self) -> &'static str {
        match self {
            RegRefusal::Version => "bad-protx-version",
            RegRefusal::NotRegular => "evolite-shared-not-regular",
            RegRefusal::Mode => "bad-protx-mode",
            RegRefusal::NotShared => "evolite-shared-no-shares",
            RegRefusal::External => "bad-protx-shares-external",
            RegRefusal::OwnerKey => "bad-protx-shares-owner-key",
            RegRefusal::Payouts => "bad-protx-shares-payouts",
            RegRefusal::KeyNull => "bad-protx-key-null",
            RegRefusal::Shares(r) => r.reason(),
        }
    }
}

/// A shared registration's payload as Core checks its shape before anything else, in Core's
/// order, for a regular masternode: version 3, mode 0, a share table; the collateral made by
/// the funding transaction itself (no outpoint), no owner key (the share owners replace it), no
/// payouts (owner rewards follow the table), a voting key; then the table ([`check_shares`]).
/// Not checked here: the operator key's validity (a BLS parse) and the service address — the
/// offer's operator is shown to the person and Core checks both when it is sent.
pub fn check_shared_registration(
    payload: &ProviderRegistrationPayload,
) -> Result<&SharedCollateral, RegRefusal> {
    if payload.version != SHARED_PAYLOAD_VERSION {
        return Err(RegRefusal::Version);
    }
    if payload.masternode_type != ProviderMasternodeType::Regular {
        return Err(RegRefusal::NotRegular);
    }
    if payload.masternode_mode != 0 {
        return Err(RegRefusal::Mode);
    }
    let terms = payload
        .shared_collateral
        .as_ref()
        .filter(|t| !t.shares.is_empty())
        .ok_or(RegRefusal::NotShared)?;
    if payload.collateral_outpoint.txid != key_wallet::dashcore::Txid::all_zeros() {
        return Err(RegRefusal::External);
    }
    if payload.owner_key_hash != PubkeyHash::all_zeros() {
        return Err(RegRefusal::OwnerKey);
    }
    if payload.payouts.as_ref().is_some_and(|p| !p.is_empty()) {
        return Err(RegRefusal::Payouts);
    }
    if payload.voting_key_hash == PubkeyHash::all_zeros() {
        return Err(RegRefusal::KeyNull);
    }
    check_shares(terms, &payload.voting_key_hash).map_err(RegRefusal::Shares)?;
    Ok(terms)
}

#[cfg(test)]
mod tests {
    use super::*;
    use key_wallet::dashcore::ScriptBuf;
    use key_wallet::dashcore::blockdata::opcodes::all::OP_PUSHNUM_1;
    use key_wallet::dashcore::blockdata::script::Builder;

    fn key(n: u8) -> PubkeyHash {
        PubkeyHash::from_byte_array([n; 20])
    }

    fn p2pkh(n: u8) -> ScriptBuf {
        ScriptBuf::new_p2pkh(&key(n))
    }

    /// As Core's `NewShare`: a refund to its own key, no reward script, its own owner key.
    /// Share `i` refunds to key `10 + i` and is owned by key `20 + i`; the voting key is 99.
    fn share(i: u8, dash: i64) -> CollateralShare {
        CollateralShare {
            amount: dash * COIN,
            script_refund: p2pkh(10 + i),
            script_reward: ScriptBuf::new(),
            owner_key_hash: key(20 + i),
        }
    }

    fn terms(shares: Vec<CollateralShare>, period: u32, penalty: i64) -> SharedCollateral {
        SharedCollateral {
            shares,
            join_sigs: vec![],
            early_period_blocks: period,
            early_penalty: penalty,
        }
    }

    fn two() -> Vec<CollateralShare> {
        vec![share(0, 600), share(1, 400)]
    }

    /// What Core answers, as its test reads it: `None` — valid.
    fn check(shares: Vec<CollateralShare>, period: u32, penalty: i64) -> Option<&'static str> {
        check_shares(&terms(shares, period, penalty), &key(99))
            .err()
            .map(Refusal::reason)
    }

    /// Dash Core v24.0.3 `src/test/evo_sharedmn_tests.cpp:100` (`share_list_validation`), case
    /// by case with Core's reasons: valid tables, the count, the early period and the penalty.
    /// Mutants: 9 shares let through, the penalty compared with `>` — red.
    #[test]
    fn share_counts_periods_and_penalties_as_core() {
        assert_eq!(check(two(), 0, 0), None);
        assert_eq!(check(two(), MAX_EARLY_PERIOD_BLOCKS, 399 * COIN), None);
        let eight: Vec<_> = (0..8).map(|i| share(i, 125)).collect();
        assert_eq!(check(eight.clone(), 100, 100 * COIN), None);

        assert_eq!(check(vec![], 0, 0), Some("bad-protx-shares-count"));
        assert_eq!(
            check(vec![share(0, 600)], 0, 0),
            Some("bad-protx-shares-count")
        );
        let mut nine = eight;
        nine.push(share(8, 125));
        assert_eq!(check(nine, 0, 0), Some("bad-protx-shares-count"));

        assert_eq!(
            check(two(), MAX_EARLY_PERIOD_BLOCKS + 1, 0),
            Some("bad-protx-shares-early-period")
        );
        assert_eq!(check(two(), 100, -1), Some("bad-protx-shares-penalty"));
        assert_eq!(
            check(two(), 100, 400 * COIN),
            Some("bad-protx-shares-penalty")
        );
        assert_eq!(check(two(), 0, 1), Some("bad-protx-shares-penalty"));
        assert_eq!(check(two(), 100, 0), None);
    }

    /// Core's `base()` of `shared_proregtx_shape_validation`: version 3, two shares, two join
    /// signatures, everything else empty — with a voting key, as a real offer has.
    fn base() -> ProviderRegistrationPayload {
        use key_wallet::dashcore::sml::masternode_list_entry::MasternodeNetInfo;
        ProviderRegistrationPayload {
            version: SHARED_PAYLOAD_VERSION,
            masternode_type: ProviderMasternodeType::Regular,
            masternode_mode: 0,
            collateral_outpoint: key_wallet::dashcore::OutPoint::null(),
            service_address: MasternodeNetInfo::Legacy("0.0.0.0:0".parse().unwrap()),
            owner_key_hash: PubkeyHash::all_zeros(),
            operator_public_key: Default::default(),
            voting_key_hash: key(99),
            operator_reward: 0,
            script_payout: ScriptBuf::new(),
            inputs_hash: key_wallet::dashcore::hash_types::InputsHash::all_zeros(),
            signature: vec![],
            platform_node_id: None,
            platform_p2p_port: None,
            platform_http_port: None,
            payouts: Some(vec![]),
            shared_collateral: Some(terms(two(), 0, 0)),
        }
    }

    /// Dash Core v24.0.3 `src/test/evo_sharedmn_tests.cpp:198` (`shared_proregtx_shape_validation`)
    /// with Core's reasons, and evolite's own: not a share table, not a regular node.
    /// Mutants: an external collateral let through, an owner key let through — red.
    #[test]
    fn a_shared_registrations_shape_as_core() {
        let reason = |p: &ProviderRegistrationPayload| {
            check_shared_registration(p).err().map(RegRefusal::reason)
        };
        assert_eq!(reason(&base()), None);
        let with = |change: &dyn Fn(&mut ProviderRegistrationPayload)| {
            let mut p = base();
            change(&mut p);
            reason(&p)
        };
        assert_eq!(
            with(&|p| p.collateral_outpoint.txid =
                key_wallet::dashcore::Txid::from_byte_array([7; 32])),
            Some("bad-protx-shares-external")
        );
        assert_eq!(
            with(&|p| p.owner_key_hash = key(70)),
            Some("bad-protx-shares-owner-key")
        );
        assert_eq!(
            with(&|p| {
                p.payouts = Some(vec![
                key_wallet::dashcore::blockdata::transaction::special_transaction::provider_registration::MasternodePayoutShare {
                    script_payout: p2pkh(60),
                    reward: 10_000,
                },
            ])
            }),
            Some("bad-protx-shares-payouts")
        );
        assert_eq!(with(&|p| p.masternode_mode = 1), Some("bad-protx-mode"));
        assert_eq!(with(&|p| p.version = 2), Some("bad-protx-version"));
        assert_eq!(
            with(&|p| p.voting_key_hash = PubkeyHash::all_zeros()),
            Some("bad-protx-key-null")
        );
        assert_eq!(
            with(&|p| p.masternode_type = ProviderMasternodeType::HighPerformance),
            Some("evolite-shared-not-regular")
        );
        assert_eq!(
            with(&|p| p.shared_collateral = None),
            Some("evolite-shared-no-shares")
        );
        assert_eq!(
            with(&|p| p.shared_collateral = Some(terms(vec![], 1, 0))),
            Some("evolite-shared-no-shares")
        );
        assert_eq!(
            with(&|p| p.shared_collateral = Some(terms(two(), 0, 1))),
            Some("bad-protx-shares-penalty"),
            "the table's own reason"
        );
    }

    /// Dash Core v24.0.3 `src/test/evo_sharedmn_tests.cpp:522` (`split_amount_by_shares`):
    /// 600/300/100 DASH shares; 123 456 789 duffs split pro rata, the remainder to the last; a
    /// reward of 566 DASH without overflow. Mutants: the last share floored too, a 64-bit product
    /// — red.
    #[test]
    fn a_split_by_shares_is_cores() {
        let shares = vec![share(0, 600), share(1, 300), share(2, 100)];
        let total = 123_456_789;
        let parts = split_by_shares(total, &shares);
        assert_eq!(parts.iter().sum::<i64>(), total);
        assert_eq!(parts[0], total * 6 / 10);
        assert_eq!(parts[1], total * 3 / 10);
        assert_eq!(parts[2], total - parts[0] - parts[1]);
        let big = split_by_shares(566 * COIN, &shares);
        assert_eq!(big.iter().sum::<i64>(), 566 * COIN);
        assert_eq!(big[0], 566 * COIN * 6 / 10);
    }

    /// The same Core test: amounts, duplicate keys and refunds, the null key, script types and a
    /// payee that is a table owner or the voting key. Mutants: the sum not checked, a duplicate
    /// refund let through, a payee paying an owner key let through — red.
    #[test]
    fn share_amounts_keys_and_payees_as_core() {
        let with = |change: &dyn Fn(&mut Vec<CollateralShare>)| {
            let mut shares = two();
            change(&mut shares);
            check(shares, 0, 0)
        };
        assert_eq!(
            with(&|s| s[0].amount = 99 * COIN),
            Some("bad-protx-shares-amount")
        );
        assert_eq!(
            with(&|s| s[0].amount = 599 * COIN),
            Some("bad-protx-shares-amount-sum")
        );
        assert_eq!(
            with(&|s| s[0].amount = 601 * COIN),
            Some("bad-protx-shares-amount-sum")
        );

        assert_eq!(
            with(&|s| s[1].owner_key_hash = s[0].owner_key_hash),
            Some("bad-protx-shares-dup-key")
        );
        assert_eq!(
            with(&|s| s[1].script_refund = s[0].script_refund.clone()),
            Some("bad-protx-shares-dup-refund")
        );
        // Duplicate reward scripts are allowed.
        assert_eq!(
            with(&|s| {
                s[0].script_reward = p2pkh(50);
                s[1].script_reward = p2pkh(50);
            }),
            None
        );
        assert_eq!(
            with(&|s| s[0].owner_key_hash = PubkeyHash::all_zeros()),
            Some("bad-protx-shares-key-null")
        );

        let op_true = Builder::new().push_opcode(OP_PUSHNUM_1).into_script();
        assert_eq!(
            with(&|s| s[0].script_reward = op_true.clone()),
            Some("bad-protx-shares-payee")
        );
        let p2sh = ScriptBuf::new_p2sh(&op_true.script_hash());
        assert_eq!(
            with(&|s| s[0].script_reward = p2sh.clone()),
            None,
            "P2SH allowed"
        );

        assert_eq!(
            with(&|s| s[0].script_reward = ScriptBuf::new_p2pkh(&s[1].owner_key_hash)),
            Some("bad-protx-shares-payee-reuse")
        );
        assert_eq!(
            with(&|s| s[0].script_reward = p2pkh(99)),
            Some("bad-protx-shares-payee-reuse")
        );
    }
}

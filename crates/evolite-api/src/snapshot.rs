//! What a snapshot must never say, whichever core made it: the demo core checks each of its
//! snapshots against these rules, the real core's tests check theirs, and so a demo screen
//! cannot show a state the app itself would never be in.
//!
//! A [`Problem`] names the rule only — no amounts and no ids — so it can go to the journal.

use crate::{Duffs, IdentitySearch, LastReward, MasternodeStatus, Snapshot, SyncStage, Wallet};

/// A rule a snapshot breaks.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Problem {
    /// The shown identity's credits are more than all the identities' together.
    CreditsOverAll,
    /// The credits were checked in this run, yet «all» is not the sum of the identities'.
    CreditsSum,
    /// The identity the wallet works as is not among its identities.
    IdentityNotListed,
    /// An unfinished creation with neither a lock nor an identity made.
    UnfinishedIdentityEmpty,
    /// An unfinished creation names an identity the finished search did not find.
    UnfinishedIdentityNotFound,
    /// A masternode is «working» while the masternode lists are not in yet.
    ActiveBeforeLists,
    /// «Mixed»: «Max» above what can be spent, or no rounds to count a coin mixed by.
    MixedOver,
    /// A share of a shared masternode larger than the whole, or a place past the last share.
    ShareOverTotal,
    /// An operation in a block above the chain's tip as the sync knows it. Not checked before
    /// the sync knows any heights ([`SyncStage::Connecting`]).
    ProofAheadOfSync,
    /// An amount outside the nonnegative range of [`Duffs`]; which one, by name.
    AmountOutOfRange(&'static str),
}

impl Problem {
    /// Its name in the journal.
    pub fn name(self) -> &'static str {
        match self {
            Problem::CreditsOverAll => "credits_over_all",
            Problem::CreditsSum => "credits_sum",
            Problem::IdentityNotListed => "identity_not_listed",
            Problem::UnfinishedIdentityEmpty => "unfinished_identity_empty",
            Problem::UnfinishedIdentityNotFound => "unfinished_identity_not_found",
            Problem::ActiveBeforeLists => "active_before_lists",
            Problem::MixedOver => "mixed_over",
            Problem::ShareOverTotal => "share_over_total",
            Problem::ProofAheadOfSync => "proof_ahead_of_sync",
            Problem::AmountOutOfRange(_) => "amount_out_of_range",
        }
    }
}

/// Every rule `s` breaks, each once; empty for a snapshot that holds together.
pub fn problems(s: &Snapshot) -> Vec<Problem> {
    let mut found = Vec::new();
    let Some(w) = &s.wallet else {
        return found;
    };
    credits(w, &mut found);
    identities(w, &mut found);
    mixed(w, &mut found);
    masternodes(s, w, &mut found);
    proofs(s, w, &mut found);
    amounts(w, &mut found);
    found
}

/// The credits of the shown identity and of them all. A layer not read is not checked; what an
/// interrupted operation holds is in no layer.
fn credits(w: &Wallet, found: &mut Vec<Problem>) {
    let b = &w.balances;
    if !b.credits_read {
        return;
    }
    if b.credits > b.all_credits {
        found.push(Problem::CreditsOverAll);
    }
    // Exact, in duffs: every identity's credits were read in this run.
    let sum: Option<i128> = w
        .identities
        .iter()
        .map(|row| row.credits.map(i128::from))
        .sum();
    if b.credits_checked && sum != Some(i128::from(b.all_credits)) {
        found.push(Problem::CreditsSum);
    }
}

/// The identity worked as, and a creation cut short, against the identities found.
fn identities(w: &Wallet, found: &mut Vec<Problem>) {
    let listed = |id: &str| w.identities.iter().any(|i| i.id == id);
    if let Some(shown) = &w.identity
        && !listed(&shown.id)
    {
        found.push(Problem::IdentityNotListed);
    }
    let Some(unfinished) = &w.unfinished_identity else {
        return;
    };
    match (&unfinished.identity, unfinished.locked) {
        (None, None) => found.push(Problem::UnfinishedIdentityEmpty),
        (Some(id), _) if w.identity_search == IdentitySearch::Done && !listed(id) => {
            found.push(Problem::UnfinishedIdentityNotFound);
        }
        _ => {}
    }
}

/// The CoinJoin account: «Max» is within what is fully mixed, and there are rounds to mix by.
fn mixed(w: &Wallet, found: &mut Vec<Problem>) {
    if let Some(m) = &w.balances.mixed
        && (m.max > m.spendable || m.rounds_needed == 0)
    {
        found.push(Problem::MixedOver);
    }
}

/// «Working» is what the checked list says: before the lists are in, no node is.
fn masternodes(s: &Snapshot, w: &Wallet, found: &mut Vec<Problem>) {
    let lists_in = !matches!(
        s.sync.stage,
        SyncStage::Connecting | SyncStage::Headers | SyncStage::Masternodes | SyncStage::Quorums
    );
    if !lists_in
        && w.masternodes
            .iter()
            .any(|n| n.status == MasternodeStatus::Active)
    {
        found.push(Problem::ActiveBeforeLists);
    }
    if w.masternodes
        .iter()
        .filter_map(|n| n.share.as_ref())
        .any(|share| share.mine > share.total || share.index >= share.of)
    {
        found.push(Problem::ShareOverTotal);
    }
}

/// No operation sits in a block the sync has not heard of. Before any heights are known
/// (`SyncStage::Connecting`; tip and headers are the unknown-height zero), the saved history has
/// no tip to compare against yet.
fn proofs(s: &Snapshot, w: &Wallet, found: &mut Vec<Problem>) {
    if s.sync.stage == SyncStage::Connecting {
        return;
    }
    let tip = s.sync.tip_height.max(s.sync.headers_height);
    if w.activity
        .iter()
        .chain(&w.pool.operations)
        .any(|a| {
            a.block.is_some_and(|block| block > tip)
                || matches!(a.detail.as_ref().and_then(|detail| detail.confirm.as_ref()), Some(crate::Confirm::ChainLock { block }) if *block > tip)
        })
    {
        found.push(Problem::ProofAheadOfSync);
    }
}

/// Each amount the wallet holds or has locked fits in a nonnegative [`Duffs`].
fn amounts(w: &Wallet, found: &mut Vec<Problem>) {
    let b = &w.balances;
    let mut named: Vec<(&'static str, Duffs)> = vec![("core", b.core), ("shielded", b.shielded)];
    if b.credits_read {
        named.extend([("credits", b.credits), ("all_credits", b.all_credits)]);
    }
    if b.platform_address_read {
        named.push(("platform_address", b.platform_address));
    }
    if let Some(m) = &b.mixed {
        named.extend([
            ("mixed_spendable", m.spendable),
            ("mixed_unfinished", m.unfinished),
            ("mixed_checking", m.checking),
            ("mixed_max", m.max),
        ]);
        if i128::from(m.spendable) + i128::from(m.unfinished) + i128::from(m.checking)
            > i128::from(Duffs::MAX)
        {
            found.push(Problem::AmountOutOfRange("mixed"));
        }
    }
    named.extend(
        w.identities
            .iter()
            .filter_map(|i| i.credits)
            .map(|c| ("identity_credits", c)),
    );
    let held = [
        (
            "unfinished_identity",
            w.unfinished_identity.as_ref().and_then(|u| u.locked),
        ),
        (
            "unfinished_pool_identity",
            w.unfinished_pool_identity.as_ref().map(|u| u.exit),
        ),
        (
            "unfinished_top_up",
            w.unfinished_top_up.as_ref().map(|u| u.locked),
        ),
        (
            "unfinished_address_top_up",
            w.unfinished_address_top_up.as_ref().map(|u| u.locked),
        ),
        ("unfinished_shield", w.pool.unfinished_shield),
    ];
    // A refund replaces the exit, and a funding fee is part of the lock.
    // Validate them independently without adding the same funds twice.
    named.extend(
        w.unfinished_pool_identity
            .as_ref()
            .and_then(|u| u.refused)
            .map(|amount| ("unfinished_pool_refund", amount)),
    );
    named.extend(
        w.unfinished_address_top_up
            .as_ref()
            .map(|u| ("unfinished_address_fee", u.on_top)),
    );
    let held_total: i128 = held
        .iter()
        .filter_map(|(_, amount)| amount.map(i128::from))
        .sum();
    if held_total > i128::from(Duffs::MAX) {
        found.push(Problem::AmountOutOfRange("unfinished_total"));
    }
    named.extend(held.into_iter().filter_map(|(name, a)| Some((name, a?))));
    for node in &w.masternodes {
        if let LastReward::Known { amount, .. } = node.last_reward {
            named.push(("masternode_reward", amount));
        }
        if let Some(share) = &node.share {
            named.extend([
                ("share_mine", share.mine),
                ("share_total", share.total),
                ("share_penalty", share.penalty),
            ]);
        }
    }
    let mut said: Vec<&'static str> = Vec::new();
    for (name, amount) in named {
        if amount < 0 && !said.contains(&name) {
            said.push(name);
            found.push(Problem::AmountOutOfRange(name));
        }
    }
}

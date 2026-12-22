//! The rules of `evolite_api::snapshot::problems`, each on the demo's own snapshot: broken, it
//! is the one problem said; put right, none is.

use crate::demo::{demo_wallet, demo_wallets, synced};
use evolite_api::snapshot::{Problem, problems};
use evolite_api::{
    IdentitySearch, Masternode, MasternodeKind, MasternodeShare, MasternodeStatus, Snapshot,
    SyncStage, UnfinishedIdentity, VaultState, Wallet,
};

/// The demo's first snapshot, as the demo core sends it.
fn snapshot() -> Snapshot {
    Snapshot {
        private_contacts: Default::default(),
        network: evolite_common::network::current(),
        platform_protocol: Some(15),
        core_budget: Default::default(),
        sync: synced(),
        core_v24: Default::default(),
        vault: VaultState::Unlocked,
        wallet: Some(demo_wallet(0)),
        demo: true,
        elsewhere: false,
        fiat: None,
        update: None,
        advanced_features: false,
        advanced_allowed: false,
        wallets: demo_wallets(0),
        adding_wallet: false,
    }
}

/// The demo's snapshot with `change` made to its wallet.
fn with(change: impl FnOnce(&mut Wallet)) -> Snapshot {
    let mut s = snapshot();
    change(s.wallet.as_mut().expect("the demo's wallet"));
    s
}

fn node(status: MasternodeStatus, share: Option<MasternodeShare>) -> Masternode {
    Masternode {
        pro_tx: "07".repeat(32),
        kind: MasternodeKind::Regular,
        service: None,
        status,
        payout: None,
        collateral: None,
        last_reward: evolite_api::LastReward::Unknown,
        voting_key: None,
        can_vote: evolite_api::VotingKeySource::No,
        voting_only: false,
        share,
    }
}

fn share(mine: i64, total: i64, index: u16, of: u16) -> MasternodeShare {
    MasternodeShare {
        mine,
        total,
        index,
        of,
        early_until: None,
        penalty: 0,
        reward_address: None,
        refund_address: None,
        others: Vec::new(),
    }
}

#[test]
fn the_demos_own_snapshot_has_no_problems() {
    assert_eq!(problems(&snapshot()), []);
}

#[test]
fn a_snapshot_without_a_wallet_has_none() {
    let mut s = snapshot();
    s.wallet = None;
    assert_eq!(problems(&s), []);
}

#[test]
fn the_shown_credits_are_not_more_than_all() {
    let broken = with(|w| w.balances.credits = w.balances.all_credits + 1);
    assert_eq!(problems(&broken), [Problem::CreditsOverAll]);
    // A layer not read is not checked.
    let not_read = with(|w| {
        w.balances.credits = w.balances.all_credits + 1;
        w.balances.credits_read = false;
    });
    assert_eq!(problems(&not_read), []);
}

#[test]
fn all_credits_are_the_sum_of_the_identities_once_checked() {
    let broken = with(|w| w.balances.all_credits += 1);
    assert_eq!(problems(&broken), [Problem::CreditsSum]);
    // Kept from an earlier run, not checked in this one: the sum is not asked yet.
    let kept = with(|w| {
        w.balances.all_credits += 1;
        w.balances.credits_checked = false;
    });
    assert_eq!(problems(&kept), []);
    // A checked total requires an amount for each identity.
    let unread = with(|w| {
        w.balances.all_credits += 1;
        w.identities[0].credits = None;
    });
    assert_eq!(problems(&unread), [Problem::CreditsSum]);
}

#[test]
fn the_identity_worked_as_is_among_the_identities() {
    let broken = with(|w| {
        w.identity.as_mut().expect("the demo's identity").id = "elsewhere".into();
    });
    assert_eq!(problems(&broken), [Problem::IdentityNotListed]);
}

#[test]
fn an_unfinished_creation_has_a_lock_or_an_identity() {
    let unfinished = |identity: Option<&str>, locked| UnfinishedIdentity {
        locked,
        name: None,
        identity: identity.map(str::to_owned),
    };
    let empty = with(|w| w.unfinished_identity = Some(unfinished(None, None)));
    assert_eq!(problems(&empty), [Problem::UnfinishedIdentityEmpty]);
    let locked = with(|w| w.unfinished_identity = Some(unfinished(None, Some(31_000_000))));
    assert_eq!(problems(&locked), []);

    let not_found = with(|w| {
        w.identity_search = IdentitySearch::Done;
        w.unfinished_identity = Some(unfinished(Some("elsewhere"), None));
    });
    assert_eq!(problems(&not_found), [Problem::UnfinishedIdentityNotFound]);
    // The search still running: it may yet find it.
    let searching = with(|w| {
        w.identity_search = IdentitySearch::Searching;
        w.unfinished_identity = Some(unfinished(Some("elsewhere"), None));
    });
    assert_eq!(problems(&searching), []);
    let found = with(|w| {
        w.identity_search = IdentitySearch::Done;
        let id = w.identities[0].id.clone();
        w.unfinished_identity = Some(unfinished(Some(&id), None));
    });
    assert_eq!(problems(&found), []);
}

#[test]
fn no_node_works_before_the_lists_are_in() {
    for stage in [
        SyncStage::Connecting,
        SyncStage::Headers,
        SyncStage::Masternodes,
        SyncStage::Quorums,
    ] {
        let mut broken = with(|w| w.masternodes = vec![node(MasternodeStatus::Active, None)]);
        broken.sync.stage = stage;
        assert_eq!(problems(&broken), [Problem::ActiveBeforeLists], "{stage:?}");
        let mut unknown = with(|w| w.masternodes = vec![node(MasternodeStatus::Unknown, None)]);
        unknown.sync.stage = stage;
        assert_eq!(problems(&unknown), [], "{stage:?}");
    }
    let mut later = with(|w| w.masternodes = vec![node(MasternodeStatus::Active, None)]);
    later.sync.stage = SyncStage::Filters;
    assert_eq!(problems(&later), []);
}

#[test]
fn mixed_sends_no_more_than_is_mixed() {
    let over = with(|w| {
        let m = w.balances.mixed.as_mut().expect("the demo's mixed coins");
        m.max = m.spendable + 1;
    });
    assert_eq!(problems(&over), [Problem::MixedOver]);
    let no_rounds = with(|w| {
        w.balances.mixed.as_mut().expect("mixed").rounds_needed = 0;
    });
    assert_eq!(problems(&no_rounds), [Problem::MixedOver]);
    let all = with(|w| {
        let m = w.balances.mixed.as_mut().expect("mixed");
        m.max = m.spendable;
    });
    assert_eq!(problems(&all), []);
    let overflow = with(|w| {
        let m = w.balances.mixed.as_mut().expect("mixed");
        m.spendable = i64::MAX;
        m.unfinished = 1;
    });
    assert_eq!(problems(&overflow), [Problem::AmountOutOfRange("mixed")]);
    let none = with(|w| w.balances.mixed = None);
    assert_eq!(problems(&none), []);
}

#[test]
fn mixed_checking_transition() {
    use evolite_api::Mixed;

    let amount = 1_000_010;
    let checking = Mixed {
        spendable: 0,
        unfinished: 0,
        checking: amount,
        rounds_needed: 4,
        max: 0,
    };
    let snapshot_with = |mixed| with(|w| w.balances.mixed = Some(mixed));
    let pending = snapshot_with(checking);
    assert_eq!(problems(&pending), []);
    let over = snapshot_with(Mixed { max: 1, ..checking });
    assert_eq!(problems(&over), [Problem::MixedOver]);

    let total = |s: &Snapshot| {
        s.wallet
            .as_ref()
            .expect("the demo's wallet")
            .balances
            .total()
    };
    let without_mixed = with(|w| w.balances.mixed = None);
    assert_eq!(total(&pending), total(&without_mixed) + amount);
    for (spendable, unfinished, max) in [(amount, 0, 1), (0, amount, 0)] {
        let resolved = snapshot_with(Mixed {
            spendable,
            unfinished,
            checking: 0,
            max,
            ..checking
        });
        assert_eq!(problems(&resolved), []);
        assert_eq!(total(&resolved), total(&pending), "{spendable} spendable");
    }
}

#[test]
fn a_share_is_within_the_whole() {
    let active = MasternodeStatus::Active;
    let over = with(|w| w.masternodes = vec![node(active, Some(share(600, 500, 0, 2)))]);
    assert_eq!(problems(&over), [Problem::ShareOverTotal]);
    let past = with(|w| w.masternodes = vec![node(active, Some(share(100, 500, 2, 2)))]);
    assert_eq!(problems(&past), [Problem::ShareOverTotal]);
    let right = with(|w| w.masternodes = vec![node(active, Some(share(100, 500, 1, 2)))]);
    assert_eq!(problems(&right), []);
}

#[test]
fn no_operation_is_in_a_block_above_the_tip() {
    let tip = synced().tip_height;
    let broken = with(|w| w.activity[0].block = Some(tip + 1));
    assert_eq!(problems(&broken), [Problem::ProofAheadOfSync]);
    let at_tip = with(|w| w.activity[0].block = Some(tip));
    assert_eq!(problems(&at_tip), []);
}

#[test]
fn no_proof_is_ahead_before_the_sync_heights_are_known() {
    let connecting = |s: &mut Snapshot| {
        s.sync.stage = SyncStage::Connecting;
        s.sync.tip_height = 0;
        s.sync.headers_height = 0;
    };
    let mut block = with(|w| {
        for a in &mut w.activity {
            a.block = None;
            a.detail = None;
        }
        w.activity[0].block = Some(100);
    });
    connecting(&mut block);
    assert_eq!(problems(&block), []);

    let mut chainlock = with(|w| {
        for a in &mut w.activity {
            a.block = None;
            a.detail = None;
        }
        w.activity[0].detail = Some(Box::new(evolite_api::Detail {
            confirm: Some(evolite_api::Confirm::ChainLock { block: 100 }),
            ..Default::default()
        }));
    });
    connecting(&mut chainlock);
    assert_eq!(problems(&chainlock), []);
}

#[test]
fn proofs_are_checked_once_the_sync_heights_are_known() {
    let tip = synced().tip_height;
    for stage in [SyncStage::Headers, SyncStage::Done] {
        let mut ahead = with(|w| w.activity[0].block = Some(tip + 1));
        ahead.sync.stage = stage;
        assert_eq!(problems(&ahead), [Problem::ProofAheadOfSync], "{stage:?}");

        let mut at_tip = with(|w| w.activity[0].block = Some(tip));
        at_tip.sync.stage = stage;
        assert_eq!(problems(&at_tip), [], "{stage:?}");

        let mut known_zero = with(|w| {
            for a in &mut w.activity {
                a.block = None;
                a.detail = None;
            }
            w.activity[0].block = Some(1);
        });
        known_zero.sync.stage = stage;
        known_zero.sync.tip_height = 0;
        known_zero.sync.headers_height = 0;
        assert_eq!(
            problems(&known_zero),
            [Problem::ProofAheadOfSync],
            "{stage:?}"
        );
    }
}

#[test]
fn amounts_and_held_totals_fit_in_nonnegative_duffs() {
    let below = with(|w| w.balances.core = -1);
    assert_eq!(problems(&below), [Problem::AmountOutOfRange("core")]);
    let most = with(|w| w.pool.unfinished_shield = Some(i64::MAX));
    assert_eq!(problems(&most), []);
    let overflow = with(|w| {
        w.pool.unfinished_shield = Some(i64::MAX);
        w.unfinished_top_up = Some(evolite_api::UnfinishedTopUp {
            locked: 1,
            awaiting_chain_lock: false,
        });
    });
    assert_eq!(
        problems(&overflow),
        [Problem::AmountOutOfRange("unfinished_total")]
    );
    let refund = with(|w| {
        w.unfinished_pool_identity = Some(evolite_api::UnfinishedPoolIdentity {
            exit: 2,
            refused: Some(-1),
            sent_at: 0,
            name: None,
            not_delivered: false,
            refusal_address: String::new(),
        })
    });
    assert_eq!(
        problems(&refund),
        [Problem::AmountOutOfRange("unfinished_pool_refund")]
    );
    let fee = with(|w| {
        w.unfinished_address_top_up = Some(evolite_api::UnfinishedAddressTopUp {
            lock: format!("{}:0", "ab".repeat(32)),
            locked: 2,
            address: String::new(),
            on_top: -1,
            holds_back: true,
        })
    });
    assert_eq!(
        problems(&fee),
        [Problem::AmountOutOfRange("unfinished_address_fee")]
    );
    // Two identities with a wrong amount: said once.
    let twice = with(|w| {
        w.balances.credits_checked = false;
        for identity in &mut w.identities {
            identity.credits = Some(-1);
        }
    });
    assert_eq!(
        problems(&twice),
        [Problem::AmountOutOfRange("identity_credits")]
    );
}

#[test]
fn unread_layers_do_not_validate_saved_placeholders() {
    let unread = with(|w| {
        w.balances.platform_address_read = false;
        w.balances.platform_address = -1;
        w.balances.credits_read = false;
        w.balances.credits = -1;
        w.balances.all_credits = -1;
    });
    assert_eq!(problems(&unread), []);
}

#[test]
fn a_malformed_identity_sum_is_reported_without_overflow() {
    let invalid = with(|w| {
        w.balances.credits_read = true;
        w.balances.credits_checked = true;
        for identity in &mut w.identities {
            identity.credits = Some(i64::MAX);
        }
    });
    assert!(problems(&invalid).contains(&Problem::CreditsSum));
}

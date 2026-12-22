//! Wallet data for named demo startup states.
use evolite_api::Snapshot;
pub mod mixing;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ContactFixture {
    Mixed,
    Private,
    Legacy,
    LegacyBlocked,
    Adopted,
    Unsupported,
    Disconnected,
    Unfunded,
    Restoring,
    RestoreFailed,
    Unread,
    Unsaved,
    MissingKeys,
    Mismatch,
    Network,
    Unresolved,
    Pending,
    Channels,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    Contacts(ContactFixture),
    Budget(&'static str),
    CollateralCoins,
    SharedMasternode { dissolved: bool },
    Masternodes { statuses: bool },
    Voting(VotingFixture),
    MasternodeRewards,
    MasternodeRewardsMissingKey,
    UnknownProfileFee,
    MixingDay(bool),
    EarlierAddresses,
    Tokens(TokenState),
    SetAside(evolite_api::LocalFile),
    LongTitle,
    LongNote,
    Withdrawal,
    EmptyNetwork,
    LockCoins(bool),
    PoolUnread(bool),
    PoolIdentity(PoolState),
    InterruptedAddressFunding(bool),
    ContestedNames(bool),
    CoreChecked(bool),
    NoDecryption,
    ForeignKey,
    LongIdentities,
    InterruptedTopUp(bool),
    NoIdentity(bool),
    NoEncryption,
    NoSignIn,
    SecondIdentity,
    InterruptedIdentity,
    InterruptedShield,
    StaleRate,
    UncheckedMixedBalance,
    UnsignableCoins,
    PasswordEachSend,
    ManyCoins,
    NoCredits,
    GiveUpHistory,
}

/// Data states of the names voting screens.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum VotingFixture {
    /// The original single-contest mock.
    Off,
    Contests,
    ContestsPartial,
    ContestsError,
    AllVoted,
    EmptyContests,
    NodesLoading,
    VoteFlow,
    NoNodes,
    OutcomesMixed,
    ContestEnded,
}

#[derive(Clone, Copy, Default)]
pub struct Scenario {
    pub stall: Option<Stall>,
    pub frozen_now: Option<i64>,
    pub state: &'static [State],
}

impl Scenario {
    /// Build the same initial wallet used by the demo worker, at the caller's time.
    pub fn snapshot(self, now: i64) -> Snapshot {
        use super::{VaultState, demo_wallet, demo_wallets, synced};
        let now = self.frozen_now.unwrap_or(now);
        let mut snapshot = Snapshot {
            platform_protocol: Some(15),
            private_contacts: evolite_api::PrivateContacts {
                channel: evolite_api::ContactsChannel::Public,
                ..Default::default()
            },
            network: evolite_common::network::current(),
            core_budget: Default::default(),
            sync: synced(),
            core_v24: Default::default(),
            vault: VaultState::Unlocked,
            wallet: Some(demo_wallet(now)),
            demo: true,
            elsewhere: false,
            fiat: None,
            update: None,
            advanced_features: false,
            advanced_allowed: false,
            wallets: demo_wallets(now),
            adding_wallet: false,
        };
        self.apply(&mut snapshot, now);
        snapshot
    }

    pub(crate) fn apply_token_page(self, snapshot: &mut Snapshot, now: i64) {
        for &state in self.state {
            if let State::Tokens(token @ (TokenState::Names | TokenState::PageDestroy)) = state {
                tokens_state(snapshot, token, now);
            }
        }
    }

    pub fn opens_advanced(self) -> bool {
        self.state.iter().any(|state| {
            matches!(
                state,
                State::PoolIdentity(PoolState::Core) | State::NoIdentity(true)
            )
        })
    }

    #[allow(clippy::too_many_lines, reason = "one match over named states")]
    pub fn apply(self, snapshot: &mut Snapshot, now: i64) {
        let now = self.frozen_now.unwrap_or(now);
        if let Some(stall) = self.stall {
            stall.apply(snapshot, now);
        }
        for &state in self.state {
            match state {
                State::Contacts(fixture) => super::contacts::configure(snapshot, fixture, now),
                State::Budget(preset) => budget_state(snapshot, preset),
                State::CollateralCoins => {
                    if let Some(wallet) = snapshot.wallet.as_mut() {
                        collateral_wallet(wallet, now);
                    }
                }
                State::SharedMasternode { dissolved } => {
                    snapshot.network = evolite_api::Network::Testnet;
                    if let Some(wallet) = snapshot.wallet.as_mut() {
                        let mut nodes = demo_masternodes(false, now);
                        nodes.truncate(1);
                        let node = &mut nodes[0];
                        node.collateral = None;
                        node.last_reward = evolite_api::LastReward::Unknown;
                        if dissolved {
                            node.status = evolite_api::MasternodeStatus::Dissolved;
                        }
                        node.share = Some(evolite_api::MasternodeShare {
                            mine: 25_000_000_000,
                            total: 100_000_000_000,
                            index: 0,
                            of: 3,
                            early_until: Some(snapshot.sync.headers_height.saturating_add(1000)),
                            penalty: 500_000_000,
                            refund_address: node.payout.take(),
                            reward_address: Some("yReward8RkT2vW6nX4mB9cJ3hL7sD5fG1a".into()),
                            others: vec![
                                "yPeer1W6nX4mB9cJ3hL7sD5fG1aZ8e4kT2".into(),
                                "yPeer2W6nX4mB9cJ3hL7sD5fG1aZ8e4kT2".into(),
                            ],
                        });
                        wallet.activity = share_history(node, now, snapshot.sync.headers_height);
                        wallet.masternodes = nodes;
                    }
                }
                State::Masternodes { statuses } => {
                    if let Some(wallet) = snapshot.wallet.as_mut() {
                        wallet.masternodes = demo_masternodes(statuses, now);
                    }
                }
                State::Voting(fixture) => voting_state(snapshot, fixture),
                State::MasternodeRewards => {
                    if let Some(wallet) = snapshot.wallet.as_mut() {
                        wallet.masternodes = demo_masternodes(false, now);
                        if let Some(evonode) = wallet
                            .masternodes
                            .iter_mut()
                            .find(|node| node.kind == evolite_api::MasternodeKind::Evonode)
                        {
                            evonode.payout = Some(REWARD_PAYOUT.into());
                        }
                        wallet.core_address = REWARD_RECIPIENT.into();
                    }
                }
                State::MasternodeRewardsMissingKey => {
                    if let Some(wallet) = snapshot.wallet.as_mut() {
                        wallet.masternodes = demo_masternodes(false, now);
                        if let Some(evonode) = wallet
                            .masternodes
                            .iter_mut()
                            .find(|node| node.kind == evolite_api::MasternodeKind::Evonode)
                        {
                            evonode.payout = Some(REWARD_PAYOUT.into());
                        }
                        wallet.core_address = REWARD_RECIPIENT.into();
                    }
                }
                State::UnknownProfileFee => unknown_profile_fee_state(snapshot),
                State::MixingDay(overview) => mixing_day_state(snapshot, overview, now),
                State::EarlierAddresses => earlier_addresses_state(snapshot, now),
                State::Tokens(state) => tokens_state(snapshot, state, now),
                State::SetAside(file) => {
                    if let Some(wallet) = snapshot.wallet.as_mut() {
                        wallet.set_aside.push(evolite_api::SetAside {
                            file,
                            path: demo_set_aside_dir()
                                .join(format!("{file:?}.json.unreadable-1763302200"))
                                .to_string_lossy()
                                .into_owned(),
                        });
                    }
                }

                State::Withdrawal => {
                    if let Some(wallet) = snapshot.wallet.as_mut() {
                        super::demo::queue_withdrawal(wallet, now);
                    }
                }
                State::LongTitle => long_title_state(snapshot),
                State::LongNote => {
                    if let Some(w) = snapshot.wallet.as_mut()
                        && let Some(line) = w.activity.iter_mut().find(|a| a.note.is_some())
                    {
                        line.note = Some(
                "مقابل تصميم الشعار والهوية البصرية الكاملة للمتجر الجديد في وسط المدينة · الفاتورة رقم 14"
                    .into(),
            );
                    }
                }

                State::EmptyNetwork => {
                    snapshot.wallets.clear();
                }
                State::LockCoins(many) => lock_coins_state(snapshot, many),
                State::PoolUnread(kept) => {
                    if let Some(w) = snapshot.wallet.as_mut() {
                        w.pool.checked_at = None;
                        if !kept {
                            w.balances.shielded = 0;
                        }
                    }
                }
                State::PoolIdentity(which) => {
                    pool_identity_state(snapshot, which, now);
                }
                State::InterruptedAddressFunding(recovered) => {
                    interrupted_address_funding_state(snapshot, recovered)
                }
                State::ContestedNames(hidden) => contested_names_state(snapshot, hidden, now),
                State::CoreChecked(checked) => core_checked_state(snapshot, checked, now),
                State::NoDecryption => {
                    if let Some(id) = snapshot.wallet.as_mut().and_then(|w| w.identity.as_mut()) {
                        id.keys.retain(|k| !k.decrypts);
                    }
                }
                State::ForeignKey => {
                    if let Some(key) = snapshot
                        .wallet
                        .as_mut()
                        .and_then(|w| w.identity.as_mut())
                        .and_then(|i| i.keys.iter_mut().find(|k| k.id == 6))
                    {
                        key.owner = evolite_api::KeyOwner::Other;
                    }
                }
                State::LongIdentities => long_identities_state(snapshot),
                State::InterruptedTopUp(awaiting_chain_lock) => {
                    if let Some(w) = snapshot.wallet.as_mut() {
                        w.unfinished_top_up = Some(evolite_api::UnfinishedTopUp {
                            locked: 50_000_000,
                            awaiting_chain_lock,
                        });
                    }
                }
                State::NoIdentity(workshop) => no_identity_state(snapshot, workshop),

                State::NoEncryption => {
                    if let Some(id) = snapshot.wallet.as_mut().and_then(|w| w.identity.as_mut()) {
                        id.keys
                            .retain(|k| k.purpose != evolite_api::KeyPurpose::Encryption);
                    }
                }
                State::NoSignIn => {
                    if let Some(key) = snapshot
                        .wallet
                        .as_mut()
                        .and_then(|w| w.identity.as_mut())
                        .and_then(|i| i.keys.iter_mut().find(|k| k.id == 1))
                    {
                        key.disabled_at = Some(1_762_300_800);
                    }
                }
                State::SecondIdentity => {
                    if let Some(id) = snapshot.wallet.as_mut().and_then(|w| w.identity.as_mut()) {
                        id.slot = 1;
                    }
                }
                State::InterruptedShield => {
                    if let Some(w) = snapshot.wallet.as_mut() {
                        w.pool.unfinished_shield = Some(30_000_000);
                    }
                }
                State::InterruptedIdentity => {
                    if let Some(w) = snapshot.wallet.as_mut() {
                        w.unfinished_identity = Some(evolite_api::UnfinishedIdentity {
                            identity: None,
                            locked: Some(31_000_000),
                            name: None,
                        });
                    }
                }
                State::StaleRate => {
                    if let Some(rate) = snapshot.fiat.as_mut() {
                        rate.at = now - 2 * 60 * 60;
                    }
                }
                State::UncheckedMixedBalance => {
                    if let Some(w) = snapshot.wallet.as_mut() {
                        w.balances.core_as_of = Some(evolite_api::CoreAsOf::Checked(now - 60 * 60));
                    }
                }
                State::UnsignableCoins => {
                    if let Some(w) = snapshot.wallet.as_mut() {
                        w.fees.core_unsignable = 100_000;
                    }
                }
                State::PasswordEachSend => {
                    if let Some(w) = snapshot.wallet.as_mut() {
                        w.password_each_send = true;
                    }
                }
                State::ManyCoins => {
                    if let Some(wallet) = snapshot.wallet.as_mut() {
                        many_coins_balances(wallet, now);
                    }
                }
                State::NoCredits => {
                    if let Some(wallet) = snapshot.wallet.as_mut() {
                        wallet.balances.credits = 0;
                        wallet.balances.credits_checked = true;
                    }
                }
                State::GiveUpHistory => {
                    if let Some(wallet) = snapshot.wallet.as_mut()
                        && !wallet.activity.iter().any(|a| {
                            matches!(a.kind, evolite_api::ActivityKind::NameGivenUp { .. })
                        })
                    {
                        let day = 86_400;
                        wallet.activity.insert(
                            0,
                            crate::demo::name_given_up_line(
                                "satoshi-workshop-notes",
                                false,
                                now - 2 * day,
                            ),
                        );
                        wallet.activity.insert(
                            1,
                            crate::demo::name_given_up_line("old-name", true, now - 5 * day),
                        );
                        // History reads newest first: the earlier lines stay below today's.
                        wallet.activity.sort_by_key(|a| std::cmp::Reverse(a.at));
                    }
                }
            }
        }
    }
}

/// The history frames include ChainLocked blocks at the designer's original heights.
fn include_history_through(sync: &mut evolite_api::SyncInfo, block: u32) {
    sync.tip_height = sync.tip_height.max(block);
    sync.headers_height = sync.headers_height.max(block);
    sync.filters_height = sync.filters_height.max(block);
}

fn many_coins_balances(w: &mut evolite_api::Wallet, now: i64) {
    let coins = crate::many_coins(now);
    let (mixing, ordinary): (Vec<_>, Vec<_>) = coins.iter().partition(|c| c.mixing.is_some());
    w.balances.core = ordinary.iter().map(|c| c.value).sum();
    w.balances.core_addresses = 30;
    let unfinished = mixing.iter().map(|c| c.value).sum();
    let mixed = w.balances.mixed.get_or_insert(evolite_api::Mixed {
        spendable: 0,
        unfinished: 0,
        checking: 0,
        rounds_needed: crate::MANY_COINS_ROUNDS,
        max: 0,
    });
    mixed.unfinished = unfinished;
    mixed.rounds_needed = crate::MANY_COINS_ROUNDS;
}

pub fn long_identities(first: &evolite_api::IdentityChoice) -> Vec<evolite_api::IdentityChoice> {
    let mut all = vec![evolite_api::IdentityChoice {
        name: Some("werner555-the-first-identity-with-a-very-long-name".into()),
        ..first.clone()
    }];
    let ready = evolite_api::IdentityReady {
        ours: true,
        sign_in: true,
        dashpay: true,
        master_ours: true,
    };
    for i in 1..10u32 {
        let state = match i {
            1 => Some(evolite_api::IdentityReady::default()),
            2 => Some(evolite_api::IdentityReady {
                sign_in: false,
                ..ready
            }),
            3 => Some(evolite_api::IdentityReady {
                dashpay: false,
                ..ready
            }),
            5 => None,
            _ => Some(ready),
        };
        all.push(evolite_api::IdentityChoice {
            id: format!("{i}Hk2Wm4nPq8rSt3uVw5xYz6aBc9dEf2gHj7kLm1n9QwP"),
            name: (i != 9).then(|| format!("werner555-identity-number-{i}-with-a-long-name")),
            slot: i,
            credits: (i != 5).then(|| i64::from(i) * 2_500_000),
            ready: state,
        });
    }
    all
}

fn contested_names(identity: &str, now: i64) -> Vec<evolite_api::DpnsName> {
    use evolite_api::{DpnsName, NameContest, NameState};
    let day = 86_400;
    let other = "9vXqKpTzR4mWdEh8LcYb2NsFgJuA6oQi3t7nZk5yHwC";
    let contest = |ours: u32, theirs: u32, winner: Option<&str>, listed| NameContest {
        contenders: vec![(identity.to_owned(), ours), (other.to_owned(), theirs)],
        winner: winner.map(str::to_owned),
        fund: 10_000_000,
        sent_at: now - 12 * day,
        checked_at: Some(now - 90),
        listed,
        notice_closed: false,
        result_notice_closed: false,
        link: None,
        link_written: false,
    };
    let name = |label: &str, state, contest| DpnsName {
        label: label.into(),
        primary: false,
        state,
        contest,
    };
    let mut names = vec![
        name("satoshi", NameState::Registered, None),
        name(
            "nakamoto-dev",
            NameState::Voting {
                join_until: now + 2 * day,
                ends_about: now + 9 * day,
                contenders: 3,
                ours: 12,
                lock: 3,
                abstain: 1,
            },
            // The claim kept a link that Platform did not take.
            Some(NameContest {
                link: Some("https://example.com/sam".into()),
                ..contest(12, 9, None, true)
            }),
        ),
        name(
            "sam",
            NameState::AwaitingResult {
                ends_about: now - 3600,
            },
            Some(contest(7, 7, None, true)),
        ),
        name(
            "won",
            NameState::Won { at: now - 5 * day },
            Some(contest(20, 4, Some(identity), true)),
        ),
        name(
            "bob",
            NameState::Lost { at: now - 24 * day },
            Some(contest(3, 14, Some(other), true)),
        ),
        name(
            "zed",
            NameState::Locked { at: now - 2 * day },
            Some(contest(2, 1, None, true)),
        ),
    ];
    names[0].primary = true;
    names
}

fn contest_lines(
    who: &evolite_api::IdentityRef,
    now: i64,
    claim: evolite_api::Duffs,
    fund: evolite_api::Duffs,
) -> Vec<evolite_api::Activity> {
    use evolite_api::{Activity, ActivityKind, Chain, Detail, NameOutcome, Proof};
    let day = 86_400;
    let line = |id: u64, kind: ActivityKind, at: i64, amount: i64| {
        let (layers, flow) = evolite_common::layers::of(&kind, Chain::Platform);
        Activity {
            id,
            kind,
            chain: Chain::Platform,
            at,
            amount,
            proof: Proof::Proved,
            txid: None,
            fee: None,
            block: None,
            address: None,
            layers,
            flow,
            key: format!("contest-{id}"),
            detail: Some(Box::new(Detail {
                identity: Some(who.clone()),
                ..Default::default()
            })),
            note: None,
            rate: None,
            tax_transfer: false,
        }
    };
    // A claim's fee is its writes; the fund is the rest of what it took.
    let claimed = |mut line: Activity| {
        line.fee = Some(claim.saturating_sub(fund));
        line
    };
    vec![
        line(
            CLAIM_IDS,
            ActivityKind::NameContestEnded {
                label: "bob".into(),
                outcome: NameOutcome::Lost,
            },
            now - 24 * day,
            0,
        ),
        claimed(line(
            CLAIM_IDS + 1,
            ActivityKind::NameClaimed {
                label: "nakamoto-dev".into(),
            },
            now - 5 * day,
            -claim,
        )),
        claimed(line(
            CLAIM_IDS + 2,
            ActivityKind::NameClaimed {
                label: "bob".into(),
            },
            now - 38 * day,
            -claim,
        )),
    ]
}

const CLAIM_IDS: u64 = 9_021_000;

pub fn recovered_to(network: evolite_api::Network) -> String {
    format!(
        "{}kpmx2t8gs39wnd5v7n4k3l2qx9y8w6e5r4t3d2wd62z",
        evolite_api::address::hrp(network)
    )
}

fn pool_identity_state(s: &mut evolite_api::Snapshot, which: PoolState, now: i64) {
    if which == PoolState::Core {
        s.advanced_features = true;
    }
    let Some(w) = s.wallet.as_mut() else {
        return;
    };

    match which {
        PoolState::Short => w.balances.shielded = 1_200_000,
        PoolState::Connecting => {
            w.pool.connecting = true;
            w.pool.checked_at = None;
        }
        PoolState::Off => {
            w.pool.address = None;
            w.pool.connecting = false;
        }
        PoolState::Checking | PoolState::Refused | PoolState::Refund | PoolState::NotDelivered => {
            let refused = matches!(which, PoolState::Refused | PoolState::Refund);
            w.unfinished_pool_identity = Some(evolite_api::UnfinishedPoolIdentity {
                exit: 3_000_000,
                name: Some("satoshi-2026".into()),
                sent_at: now - 7 * 60,
                refusal_address: "tdashevo1qz7mv8w5c3n6k2r4y9x0l5p8t2h6j3d4f7g9s2a".into(),
                refused: refused.then_some(2_742_313),
                not_delivered: which == PoolState::NotDelivered,
            });
        }
        _ => {}
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PoolState {
    Core,
    Short,
    Connecting,
    Off,
    Checking,
    Refused,
    Refund,
    NotDelivered,
}

pub fn demo_set_aside_dir() -> std::path::PathBuf {
    std::env::temp_dir().join("evolite-demo")
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TokenState {
    Review,
    SendCredits,
    FirstSearch,
    FirstCount,
    Balances,
    Again,
    NoNetworkFirst,
    Pause,
    NoNetwork,
    RefreshFailed,
    NotRead,
    Newer,
    Empty,
    AllHidden,
    Mainnet,
    ClaimUnknown,
    PageDestroy,
    Names,
}

fn tokens_state(s: &mut evolite_api::Snapshot, state: TokenState, at: i64) {
    use evolite_api::tokens::{SearchState, TokenSearch};
    if state == TokenState::Mainnet {
        s.network = evolite_api::Network::Mainnet;
        return;
    }
    let Some(w) = s.wallet.as_mut() else {
        return;
    };
    configure_token_page(w, state);
    // What a claim pays is not known before it.
    if state == TokenState::ClaimUnknown {
        for row in &mut w.tokens.rows {
            if let Some(p) = row.claims.as_mut().and_then(|c| c.perpetual.as_mut()) {
                p.at_least = None;
            }
        }
        return;
    }
    // T6b: the wallet's password asked as for every spend with «Password for every send» on.
    if state == TokenState::Review {
        w.password_each_send = true;
        return;
    }
    // T6 refused: the identity's credits do not cover the fee.
    if state == TokenState::SendCredits {
        if let Some(selected) = w
            .identity
            .as_ref()
            .and_then(|identity| w.identities.iter_mut().find(|row| row.id == identity.id))
        {
            selected.credits = Some(10);
        }
        w.balances.credits = 10;
        w.balances.all_credits = w.identities.iter().filter_map(|row| row.credits).sum();
        return;
    }
    let first = |state| TokenSearch {
        state,
        stage: evolite_api::tokens::SearchStage::Contracts,
        checked: 1_840,
        total: Some(4_175),
        left_secs: Some(60),
        done: None,
        failed: false,
        failure: Default::default(),
    };
    match state {
        TokenState::FirstSearch => {
            w.tokens.rows.clear();
            w.tokens.search = first(SearchState::Running);
        }
        // The first pass before the network's count is known.
        TokenState::FirstCount => {
            w.tokens.rows.clear();
            w.tokens.search = TokenSearch {
                total: None,
                left_secs: None,
                ..first(SearchState::Running)
            };
        }
        // F: after the contracts, the balances of what was found, identity by identity.
        TokenState::Balances => {
            w.tokens.rows.clear();
            w.tokens.search = TokenSearch {
                stage: evolite_api::tokens::SearchStage::Balances { identity: 3, of: 8 },
                checked: 4_175,
                total: Some(4_175),
                left_secs: None,
                ..first(SearchState::Running)
            };
        }
        // A repeated search: the list stays, and it is not called the first (design review).
        TokenState::Again => {
            let done = w.tokens.search.done;
            w.tokens.search = TokenSearch {
                done,
                ..first(SearchState::Running)
            };
        }
        // T4 before the network's count is known: no total made up.
        TokenState::NoNetworkFirst => {
            w.tokens.rows.clear();
            w.tokens.search = TokenSearch {
                total: None,
                left_secs: None,
                ..first(SearchState::NoNetwork)
            };
        }
        TokenState::Pause => {
            w.tokens.rows.clear();
            w.tokens.search = first(SearchState::Paused { until: at + 42 });
        }
        TokenState::NoNetwork => {
            w.tokens.rows.clear();
            w.tokens.search = TokenSearch {
                left_secs: None,
                ..first(SearchState::NoNetwork)
            };
        }
        // Stopped: the network answered and its answer was not read / is of a newer
        // protocol — not «no connection».
        TokenState::NotRead | TokenState::Newer => {
            w.tokens.rows.clear();
            w.tokens.search = TokenSearch {
                left_secs: None,
                failure: if state == TokenState::Newer {
                    evolite_api::tokens::SearchFailure::NewerProtocol {
                        network: 16,
                        known: 15,
                    }
                } else {
                    evolite_api::tokens::SearchFailure::NotRead
                },
                ..first(SearchState::NoNetwork)
            };
        }
        TokenState::RefreshFailed => {
            w.tokens.search.state = SearchState::NoNetwork;
            w.tokens.search.failed = true;
        }
        TokenState::Empty => w.tokens.rows.clear(),
        // Every token hidden on the shown identity: «No tokens» and, under it,
        // «Hidden tokens (N)».
        TokenState::AllHidden => {
            let rows = std::mem::take(&mut w.tokens.rows);
            w.tokens.hidden = rows
                .into_iter()
                .map(|r| evolite_api::tokens::HiddenToken { info: r.info })
                .collect();
        }
        _ => {}
    }
}

/// The first id of [`earlier_lines`].
const EARLIER_IDS: u64 = 9_031_000;

/// How many earlier addresses the presets show (A1): 37 the wallet received at, 4 of them its
/// CoinJoin account's, left out.
pub const EARLIER_SHOWN: usize = 33;

/// Which of [`earlier_lines`]' addresses are the CoinJoin account's (R-1).
pub const EARLIER_COINJOIN: [usize; 4] = [3, 11, 19, 30];

fn earlier_lines(now: i64, ordinary: usize, tip: u32) -> Vec<evolite_api::Activity> {
    use evolite_api::{Activity, ActivityKind, Chain, Confirm, Detail, Flow, Proof, layer};
    let all = ordinary + EARLIER_COINJOIN.len();
    let mut ordinary_left = ordinary;
    (0..all.max(EARLIER_COINJOIN.iter().max().map_or(0, |m| m + 1)))
        .filter_map(|n| {
            let coinjoin = EARLIER_COINJOIN.contains(&n);
            if !coinjoin {
                if ordinary_left == 0 {
                    return None;
                }
                ordinary_left -= 1;
            }
            let address = earlier_address(n);
            let amount = 1_000_000 * (n as i64 % 7 + 1);
            let block = tip.min(1_500_000).saturating_sub(n as u32);
            let txid = format!("{:064x}", EARLIER_IDS + n as u64);
            Some(Activity {
                id: EARLIER_IDS + n as u64,
                kind: ActivityKind::Received { from: None },
                chain: Chain::Core,
                at: now - 7 * 3_600 * (n as i64 + 1),
                amount,
                proof: Proof::ChainLock,
                key: format!("core:{txid}"),
                txid: Some(txid),
                fee: None,
                block: Some(block),
                address: Some(address.clone()),
                layers: layer::CORE,
                flow: Flow::In,
                detail: Some(Box::new(Detail {
                    confirm: Some(Confirm::ChainLock { block }),
                    own_to: vec![(address, amount)],
                    coinjoin_address: coinjoin,
                    ..Default::default()
                })),
                note: None,
                rate: None,
                tax_transfer: false,
            })
        })
        .collect()
}

/// The `n`-th made-up testnet address of the presets: `y` and 33 base58 characters, the same
/// each run. A3: the third ends in «9f2c», the sixth has «xk3» in its middle.
pub fn earlier_address(n: usize) -> String {
    const B58: &[u8] = b"123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";
    let mut seed = (n as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    let mut s: Vec<u8> = (0..33)
        .map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            B58[(seed % B58.len() as u64) as usize]
        })
        .collect();
    if n == 2 {
        s[29..].copy_from_slice(b"9f2c");
    }
    if n == 5 {
        s[14..17].copy_from_slice(b"xk3");
    }
    format!("y{}", String::from_utf8(s).unwrap_or_default())
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Pause {
    Single(u32, Option<i64>),
    Savings,
    Spend,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Stall {
    Pause(Pause),
    Syncing,
    Platform { short: bool },
    Stale(u32),
    BrokenChannel,
    StuckPayment,
    UnreadableNotes,
}

impl Stall {
    fn apply(self, snapshot: &mut Snapshot, now: i64) {
        match self {
            Self::Pause(pause) => {
                let (wrong, left) = match pause {
                    Pause::Single(wrong, left) => {
                        snapshot.wallets.retain(|wallet| wallet.open);
                        (wrong, left)
                    }
                    Pause::Savings => (8, Some(252)),
                    Pause::Spend => {
                        if let Some(wallet) = snapshot.wallet.as_mut() {
                            wallet.password_each_send = true;
                        }
                        (6, Some(45))
                    }
                };
                if let Some(wallet) = snapshot.wallets.iter_mut().find(|wallet| match pause {
                    Pause::Savings => wallet.id == "5e6f7a8b",
                    _ => wallet.open,
                }) {
                    wallet.wrong_tries = wrong;
                    wallet.wait_until = left.map(|seconds| now + seconds);
                }
            }
            Self::Syncing => {
                snapshot.sync.stage = evolite_api::SyncStage::Filters;
                snapshot.sync.progress = Some(0.58);
                snapshot.sync.chainlocked = false;
            }
            Self::Platform { .. } => {
                snapshot.sync.platform = vec![
                    evolite_api::PlatformWork::Identities,
                    evolite_api::PlatformWork::Tokens,
                ];
            }
            Self::Stale(minutes) => {
                snapshot.sync.stale_minutes = Some(minutes);
            }
            Self::BrokenChannel => {
                if let Some(w) = snapshot.wallet.as_mut() {
                    for c in w
                        .contacts
                        .iter_mut()
                        .filter(|c| c.name.as_deref() == Some("alice"))
                    {
                        c.channel_broken = true;
                    }
                }
            }
            Self::StuckPayment => {
                if let Some(w) = snapshot.wallet.as_mut()
                    && let Some(line) = w.activity.iter_mut().find(|a| a.id == 3)
                    && let Some(detail) = line.detail.as_mut()
                {
                    detail.resendable = true;
                    if detail.resent_at.is_none() {
                        line.proof = evolite_api::Proof::Unconfirmed;
                        line.block = None;
                    }
                }
            }
            Self::UnreadableNotes => {
                if let Some(wallet) = snapshot.wallet.as_mut() {
                    wallet.notes_error = Some(evolite_api::NotesError::PutAside);
                }
            }
        }
    }
}

fn mixing_day_state(snapshot: &mut Snapshot, overview: bool, now: i64) {
    include_history_through(&mut snapshot.sync, 1_390_008);
    if let Some(w) = snapshot.wallet.as_mut() {
        let local_now = chrono::DateTime::from_timestamp(now, 0)
            .expect("demo timestamp")
            .with_timezone(&chrono::Local);
        mixing::with_example_day(&mut w.activity, local_now, snapshot.sync.tip_height);
        // A9's frame at any hour: the demo's lines move with the clock and its later
        // ones of yesterday took the day out of the latest five — its two newest only.
        if overview {
            let ids = mixing::EXAMPLE_IDS;
            let mut kept = 0;
            w.activity.retain(|a| {
                let example = a.id > ids && a.id <= ids + 8;
                kept += usize::from(!example);
                example || kept <= 2
            });
        }
    }
}

fn earlier_addresses_state(snapshot: &mut Snapshot, now: i64) {
    include_history_through(&mut snapshot.sync, 1_500_000);
    if let Some(wallet) = snapshot.wallet.as_mut() {
        let previous = evolite_api::receive::past_addresses(&wallet.activity, &wallet.core_address);
        wallet.activity.extend(earlier_lines(
            now,
            EARLIER_SHOWN.saturating_sub(previous.len()),
            snapshot.sync.tip_height,
        ));
        wallet
            .activity
            .sort_by_key(|activity| std::cmp::Reverse(activity.at));
    }
}

fn lock_coins_state(snapshot: &mut Snapshot, many: bool) {
    if let Some(w) = snapshot.wallet.as_mut() {
        let values = if many {
            vec![10_000; 300]
        } else {
            vec![1_000_000]
        };
        let coins: Vec<_> = values
            .into_iter()
            .enumerate()
            .map(|(n, value)| evolite_api::CoreCoin {
                value,
                fee: 226 + 148 * n as evolite_api::Duffs,
            })
            .collect();
        if many {
            w.fees.core_coins = coins.clone();
        }
        w.fees.lock_coins = coins;
        w.fees.lock_inputs_max = 100;
    }
}

fn contested_names_state(snapshot: &mut Snapshot, hidden: bool, now: i64) {
    if let Some(w) = snapshot.wallet.as_mut()
        && let Some(id) = w.identity.as_mut()
    {
        id.names = contested_names(&id.id, now);
        if hidden
            && let Some(c) = id
                .names
                .iter_mut()
                .find(|n| n.label == "bob")
                .and_then(|n| n.contest.as_mut())
        {
            c.listed = false;
        }
        // History's lines of the claims and of the lost one's result (N6).
        let who = evolite_api::IdentityRef {
            id: id.id.clone(),
            name: id.name().map(str::to_owned),
        };
        if !w.activity.iter().any(|a| a.id == CLAIM_IDS) {
            w.activity.splice(
                0..0,
                contest_lines(&who, now, w.fees.name_contested, w.fees.name_contest_fund),
            );
        }
    }
}

fn long_identities_state(snapshot: &mut Snapshot) {
    if let Some(w) = snapshot.wallet.as_mut()
        && let Some(first) = w.identities.first()
        && w.identities.len() != 10
    {
        w.identities = long_identities(first);
        w.balances.all_credits = w.identities.iter().filter_map(|i| i.credits).sum();
        w.balances.credits_checked = false;
        // The identity shown is the one chosen — its card, credits and tokens
        // under its own long name, not the demo's @satoshi.
        let chosen = w.identities[0].name.clone();
        if let Some(identity) = w.identity.as_mut() {
            // The demo identity's other names (including @satoshi-workshop-notes) would
            // still read as @satoshi beside the long name.
            identity.names.retain(|n| n.primary);
            for name in identity.names.iter_mut().filter(|n| n.primary) {
                name.label = chosen.clone().unwrap_or_default();
            }
            if let Some(profile) = identity.profile.as_mut() {
                profile.display = None;
            }
        }
        // The NFTs spread over them, so the Collection's filter has something
        // in each identity's.
        for (k, nft) in w.nfts.iter_mut().enumerate() {
            let owner = &w.identities[k % w.identities.len()];
            nft.owner_id = owner.id.clone();
            nft.owner = owner
                .name
                .as_ref()
                .map_or_else(|| owner.id.clone(), |name| format!("@{name}"));
        }
    }
}

fn interrupted_address_funding_state(snapshot: &mut Snapshot, recovered: bool) {
    if let Some(w) = snapshot.wallet.as_mut() {
        w.unfinished_address_top_up = Some(evolite_api::UnfinishedAddressTopUp {
            lock: format!("{}:0", "ab".repeat(32)),
            locked: 10_012_000,
            // After a restore: the address shown now, not the one signed for.
            address: if recovered {
                recovered_to(snapshot.network)
            } else {
                w.platform_address.clone()
            },
            on_top: w.fees.address_fund_on_top(),
            holds_back: true,
        });
    }
}

fn unknown_profile_fee_state(snapshot: &mut Snapshot) {
    if let Some(w) = snapshot.wallet.as_mut() {
        for act in w
            .activity
            .iter_mut()
            .filter(|a| a.kind == evolite_api::ActivityKind::ProfileSaved)
        {
            act.amount = 0;
            act.detail.get_or_insert_default().cost_unknown = true;
        }
    }
}

fn no_identity_state(snapshot: &mut Snapshot, workshop: bool) {
    if workshop {
        snapshot.advanced_features = true;
    }
    if let Some(w) = snapshot.wallet.as_mut() {
        w.identity = None;
        w.identities.clear();
        w.balances.credits = 0;
        w.balances.all_credits = 0;
        w.unfinished_identity = None;
        w.identity_search = evolite_api::IdentitySearch::Done;
    }
}

fn core_checked_state(snapshot: &mut Snapshot, checked: bool, now: i64) {
    if let Some(w) = snapshot.wallet.as_mut() {
        match checked {
            true => w.balances.core = 15_000_000,
            false => {
                let at = now - 20 * 60;
                w.balances.core_as_of = Some(evolite_api::CoreAsOf::Checked(at));
            }
        }
    }
}

fn long_title_state(snapshot: &mut Snapshot) {
    if let Some(w) = snapshot.wallet.as_mut()
        && let Some(line) = w.activity.iter_mut().find(|a| a.id == 14)
    {
        line.kind = evolite_api::ActivityKind::ContactRequest {
            to: "@qa-kestrel-1108b-with-a-name-long-enough-to-reach-the-cross".into(),
            accepting: true,
            ours: None,
        };
    }
}

fn configure_token_page(w: &mut evolite_api::Wallet, state: TokenState) {
    // The owner destroys frozen funds alone, so «Destroy»
    // stands beside «Unfreeze» in the frozen row; the demo gives it to a group.
    // The demo locks them for good; here this identity may change them.
    if state == TokenState::Names
        && let Some(page) = w.tokens.page.as_mut()
    {
        for s in &mut page.settings {
            if s.field == evolite_api::tokens::SettingField::Names {
                s.never = false;
                s.change = evolite_api::tokens::Right::Alone;
                s.change_who = evolite_api::tokens::Right::Alone;
                s.makers = evolite_api::tokens::Taker::ContractOwner;
                s.admins = evolite_api::tokens::Taker::ContractOwner;
            }
        }
    }
    if state == TokenState::PageDestroy
        && let Some(page) = w.tokens.page.as_mut()
    {
        for (action, right) in &mut page.actions {
            if *action == evolite_api::tokens::IssuerAction::DestroyFrozen {
                *right = evolite_api::tokens::Right::Alone;
            }
        }
    }
}

/// The collateral the demo's masternode names (`txid:vout`).
const DEMO_COLLATERAL: &str = "c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0:1";

/// The collateral of the demo's masternode, and a coin of exactly 1000 DASH that
/// no registration of the wallet names — it only looks like a collateral.
pub(super) fn collateral_coins(t: evolite_api::Timestamp) -> [evolite_api::Coin; 2] {
    let day = 24 * 60 * 60;
    let coin = |outpoint: &str, address: &str, ago, collateral| evolite_api::Coin {
        outpoint: outpoint.into(),
        value: 100_000_000_000,
        address: address.into(),
        from_contact: None,
        state: evolite_api::CoinState::Final,
        at: Some(t - ago),
        mixing: None,
        collateral: Some(collateral),
    };
    [
        coin(
            DEMO_COLLATERAL,
            "yMnK4rT8vQ2wX6pB9cJ3hL7sD5fG1aZ8eM",
            400 * day,
            evolite_api::CollateralMark::Known,
        ),
        coin(
            "c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1:0",
            "yLk7Pq2Ws5Ed8Rf1Tg4Yh6Uj9Ik3Ol0Zax",
            30 * day,
            evolite_api::CollateralMark::Likely,
        ),
    ]
}

/// The demo's masternode, an active one, whose collateral is [`DEMO_COLLATERAL`].
pub(super) const REWARD_PAYOUT: &str = "yLQmwB9hninHD8Ceh2UAqLFWCzirppNLik";
const REWARD_RECIPIENT: &str = "yLKU4EJxjbv8peagVRM3UykZDJoaUUrXSn";

fn demo_masternode(t: evolite_api::Timestamp) -> evolite_api::Masternode {
    evolite_api::Masternode {
        pro_tx: "5b3e".repeat(16),
        kind: evolite_api::MasternodeKind::Regular,
        service: Some("203.0.113.24:19999".into()),
        status: evolite_api::MasternodeStatus::Active,
        payout: Some("yMnK4rT8vQ2wX6pB9cJ3hL7sD5fG1aZ8eM".into()),
        collateral: Some(DEMO_COLLATERAL.into()),
        last_reward: evolite_api::LastReward::Known {
            at: t - 6 * 24 * 60 * 60,
            amount: 1_270_000_000,
        },
        voting_key: evolite_common::voting_key::typed_address(
            crate::DEMO_KEY_WIF,
            evolite_api::Network::Testnet,
        )
        .ok()
        .map(|(_, hash)| hash),
        can_vote: evolite_api::VotingKeySource::No,
        voting_only: false,
        share: None,
    }
}

fn share_history(node: &evolite_api::Masternode, now: i64, tip: u32) -> Vec<evolite_api::Activity> {
    use evolite_api::{Activity, ActivityKind, Chain, Confirm, Detail, Flow, Proof, layer};
    let Some(share) = &node.share else {
        return Vec::new();
    };
    let line = |id: u64, kind, amount, address: &str, age: u32, transfer| {
        let txid = format!("{id:064x}");
        let block = tip.saturating_sub(age);
        Activity {
            id,
            kind,
            chain: Chain::Core,
            at: now - i64::from(age) * 157,
            amount,
            proof: Proof::ChainLock,
            key: format!("core:{txid}"),
            txid: Some(txid),
            fee: None,
            block: Some(block),
            address: Some(address.to_owned()),
            layers: layer::CORE,
            flow: Flow::In,
            detail: Some(Box::new(Detail {
                confirm: Some(Confirm::ChainLock { block }),
                own_to: vec![(address.to_owned(), amount)],
                ..Default::default()
            })),
            note: None,
            rate: None,
            tax_transfer: transfer,
        }
    };
    let mut history = Vec::new();
    if node.status == evolite_api::MasternodeStatus::Dissolved
        && let Some(address) = &share.refund_address
    {
        history.push(line(
            7102,
            ActivityKind::ShareRefund {
                pro_tx: node.pro_tx.clone(),
            },
            share.mine,
            address,
            6,
            true,
        ));
    }
    if let Some(address) = &share.reward_address {
        for (id, age, amount) in [(7101, 120, 44_310_000), (7100, 360, 42_750_000)] {
            history.push(line(
                id,
                ActivityKind::MasternodeReward {
                    pro_tx: Some(node.pro_tx.clone()),
                    matures_in: None,
                },
                amount,
                address,
                age,
                false,
            ));
        }
    }
    history
}

/// S1, S2: the masternodes of `preset` — `masternodes`: a working masternode with
/// its last payment, a PoSe-banned evonode never paid here, a working one found only by a
/// voting key; `masternodes-statuses`: one in each of the other states.
fn demo_masternodes(statuses: bool, t: evolite_api::Timestamp) -> Vec<evolite_api::Masternode> {
    use evolite_api::{MasternodeKind::*, MasternodeStatus::*};
    let node = |n: u8, kind, status| evolite_api::Masternode {
        pro_tx: format!("{n:02x}").repeat(32),
        kind,
        service: Some(format!("203.0.113.{n}:19999")),
        status,
        payout: Some("yPq8RkT2vW6nX4mB9cJ3hL7sD5fG1aZ8e4k".into()),
        collateral: Some(format!("{}:1", format!("{:02x}", n + 0x40).repeat(32))),
        last_reward: evolite_api::LastReward::NoPayments,
        voting_key: None,
        can_vote: evolite_api::VotingKeySource::No,
        voting_only: false,
        share: None,
    };
    if statuses {
        return vec![
            node(7, Regular, Pending),
            node(8, Regular, Revoked),
            node(9, Regular, Retired),
            node(10, Regular, Unknown),
        ];
    }
    vec![
        evolite_api::Masternode {
            last_reward: evolite_api::LastReward::Known {
                at: t - 3 * 60 * 60,
                amount: 44_310_000,
            },
            voting_key: Some([0x33; 20]),
            ..node(7, Regular, Active)
        },
        evolite_api::Masternode {
            service: Some("198.51.100.4:19999".into()),
            payout: None,
            last_reward: evolite_api::LastReward::Unknown,
            ..node(4, Evonode, PoseBanned)
        },
        evolite_api::Masternode {
            payout: None,
            collateral: None,
            voting_only: true,
            last_reward: evolite_api::LastReward::Unknown,
            ..node(22, Regular, Active)
        },
    ]
}

/// Public BLS12-381 generator used by the regular node in the management demo.
/// Other demo rows have no operator key in the wallet.
pub(crate) fn demo_operator(node: &evolite_api::Masternode) -> Option<[u8; 48]> {
    const PUBLIC: [u8; 48] = [
        0x97, 0xf1, 0xd3, 0xa7, 0x31, 0x97, 0xd7, 0x94, 0x26, 0x95, 0x63, 0x8c, 0x4f, 0xa9, 0xac,
        0x0f, 0xc3, 0x68, 0x8c, 0x4f, 0x97, 0x74, 0xb9, 0x05, 0xa1, 0x4e, 0x3a, 0x3f, 0x17, 0x1b,
        0xac, 0x58, 0x6c, 0x55, 0xe8, 0x3f, 0xf9, 0x7a, 0x1a, 0xef, 0xfb, 0x3a, 0xf0, 0x0a, 0xdb,
        0x22, 0xc6, 0xbb,
    ];
    (node.pro_tx == "07".repeat(32)
        && node.kind == evolite_api::MasternodeKind::Regular
        && node.status == evolite_api::MasternodeStatus::Active
        && !node.voting_only
        && node.share.is_none())
    .then_some(PUBLIC)
}

/// The wallet with the collateral coins: in its Core balance, its masternode listed.
fn collateral_wallet(w: &mut evolite_api::Wallet, now: i64) {
    if w.masternodes.is_empty() {
        let held: evolite_api::Duffs = collateral_coins(now).iter().map(|c| c.value).sum();
        w.balances.core += held;
        w.fees.core_collateral += held;
        w.masternodes.push(demo_masternode(now));
    }
}

const VOTING_NODES: usize = 37;
const VOTING_EVONODES: usize = 9;

fn budget_state(snapshot: &mut Snapshot, preset: &str) {
    snapshot.network = evolite_api::Network::Testnet;
    if let Some(wallet) = snapshot.wallet.as_mut() {
        wallet.masternodes = demo_voting_nodes(false)
            .into_iter()
            .step_by(VOTING_EVONODES)
            .take(2)
            .rev()
            .collect();
        for node in &mut wallet.masternodes {
            if node.kind == evolite_api::MasternodeKind::Evonode {
                node.can_vote = evolite_api::VotingKeySource::Typed;
            }
        }
        if preset == "budget-readonly" {
            wallet.masternodes.clear();
        }
    }
    super::budget_demo::install(snapshot, preset);
}

fn voting_state(snapshot: &mut Snapshot, fixture: VotingFixture) {
    if fixture == VotingFixture::Off {
        return;
    }
    if let Some(wallet) = snapshot.wallet.as_mut() {
        wallet.masternodes = demo_voting_nodes(fixture == VotingFixture::NodesLoading);
    }
}

/// The ProTxHash of the `index`-th fixture node.
fn voting_pro_tx(index: usize) -> String {
    format!("{:02x}", 0xa0 + index as u8).repeat(32)
}

/// The index of a fixture node from its ProTxHash.
pub fn voting_node_index(pro_tx: &str) -> Option<usize> {
    let first = u8::from_str_radix(pro_tx.get(..2)?, 16).ok()?;
    let index = usize::from(first.checked_sub(0xa0)?);
    (index < VOTING_NODES).then_some(index)
}

fn demo_voting_nodes(loading: bool) -> Vec<evolite_api::Masternode> {
    use evolite_api::{MasternodeKind::*, MasternodeStatus::*};
    (0..VOTING_NODES)
        .map(|i| evolite_api::Masternode {
            pro_tx: voting_pro_tx(i),
            kind: if i < VOTING_EVONODES {
                Evonode
            } else {
                Regular
            },
            service: Some(format!("198.51.100.{}:19999", i + 1)),
            status: if loading { Unknown } else { Active },
            payout: Some("yPq8RkT2vW6nX4mB9cJ3hL7sD5fG1aZ8e4k".into()),
            collateral: Some(format!("{}:1", format!("{:02x}", i + 0x40).repeat(32))),
            last_reward: evolite_api::LastReward::NoPayments,
            voting_key: Some([(i + 1) as u8; 20]),
            can_vote: evolite_api::VotingKeySource::FromPhrase {
                index: (i % 20) as u32,
            },
            voting_only: false,
            share: None,
        })
        .collect()
}

/// The fixture of the voting screens in `scenario`.
pub fn voting_fixture(scenario: &Scenario) -> VotingFixture {
    scenario
        .state
        .iter()
        .find_map(|state| match state {
            State::Voting(fixture) => Some(*fixture),
            _ => None,
        })
        .unwrap_or(VotingFixture::Off)
}

fn contest_identity(seed: u8) -> String {
    format!("8rd3Ux7pQFZ2cW9yLmT4aB6nE1sK5gH3dR7VxV2mJ{seed:02}")
}

fn contender(seed: u8, label: &str, votes: u32) -> evolite_api::voting::Contender {
    evolite_api::voting::Contender {
        identity: contest_identity(seed),
        label: label.into(),
        votes,
    }
}

fn design_contests(now: evolite_api::Timestamp) -> Vec<evolite_api::voting::Contest> {
    use evolite_api::voting::Contest;
    const HOUR: i64 = 3_600;
    const DAY: i64 = 86_400;
    // A margin keeps the displayed countdown on the designed day while the demo answers.
    const MARGIN: i64 = 10 * 60;
    let ends = |offset: i64| Some(now + offset + MARGIN);
    // Ordered neither by name nor by deadline: the screen has to sort by the deadline.
    vec![
        Contest {
            normalized: "a11ce".into(),
            contenders: vec![contender(40, "alice", 2), contender(41, "Alice", 2)],
            locked: 0,
            abstained: 0,
            ends_at: ends(11 * DAY),
        },
        Contest {
            normalized: "car0l".into(),
            contenders: vec![contender(30, "carol", 0), contender(31, "Carol", 0)],
            locked: 0,
            abstained: 0,
            ends_at: ends(12 * DAY),
        },
        Contest {
            normalized: "b0b".into(),
            contenders: vec![
                contender(10, "bob", 5),
                contender(11, "Bob", 4),
                contender(12, "b0b", 2),
                contender(13, "BOB", 1),
                contender(14, "BoB", 1),
            ],
            locked: 30,
            abstained: 1,
            ends_at: ends(20 * HOUR),
        },
        Contest {
            normalized: "sat0sh1".into(),
            contenders: vec![
                contender(50, "satoshi", 7),
                contender(51, "Satoshi", 5),
                contender(52, "satoshi1", 2),
            ],
            locked: 1,
            abstained: 64,
            ends_at: ends(13 * DAY),
        },
        Contest {
            normalized: "dash".into(),
            contenders: vec![contender(20, "dash", 41), contender(21, "Dash", 12)],
            locked: 2,
            abstained: 0,
            ends_at: ends(3 * DAY),
        },
        Contest {
            normalized: "nakam0t0-dev".into(),
            contenders: vec![
                contender(1, "nakamoto-dev", 12),
                contender(2, "nakamoto-dev", 9),
            ],
            locked: 3,
            abstained: 1,
            ends_at: ends(8 * DAY),
        },
    ]
}

/// The contests shown by the fixture.
pub fn fixture_contests(
    fixture: VotingFixture,
    now: evolite_api::Timestamp,
) -> Vec<evolite_api::voting::Contest> {
    match fixture {
        VotingFixture::Off | VotingFixture::ContestsError | VotingFixture::EmptyContests => {
            Vec::new()
        }
        VotingFixture::ContestsPartial => {
            let mut contests = design_contests(now);
            if let Some(undated) = contests.iter_mut().find(|c| c.normalized == "sat0sh1") {
                undated.ends_at = None;
            }
            contests
        }
        VotingFixture::Contests
        | VotingFixture::NodesLoading
        | VotingFixture::AllVoted
        | VotingFixture::VoteFlow
        | VotingFixture::OutcomesMixed
        | VotingFixture::ContestEnded
        | VotingFixture::NoNodes => design_contests(now),
    }
}

/// The fixture votes of one node.
pub fn fixture_votes(
    fixture: VotingFixture,
    index: usize,
) -> Option<evolite_api::voting::VotesByNode> {
    use evolite_api::voting::{Choice, VotesByNode};
    if fixture == VotingFixture::Off || index >= VOTING_NODES {
        return None;
    }
    let mut votes = VotesByNode {
        has_key: true,
        allowed: 5,
        read: true,
        ..Default::default()
    };
    match fixture {
        VotingFixture::Off => return None,
        VotingFixture::Contests | VotingFixture::ContestsPartial | VotingFixture::NodesLoading => {
            if index < 31 {
                votes
                    .votes
                    .insert("b0b".into(), (Choice::For(contest_identity(10)), 1));
            }
            if index < 2 {
                votes.unresolved.insert("a11ce".into());
            }
            let choice = if index < 20 {
                Choice::For(contest_identity(30))
            } else {
                Choice::Lock
            };
            votes.votes.insert("car0l".into(), (choice, 1));
            votes.votes.insert("sat0sh1".into(), (Choice::Abstain, 1));
        }
        VotingFixture::AllVoted => {
            for label in ["b0b", "dash", "nakam0t0-dev", "a11ce", "car0l", "sat0sh1"] {
                votes
                    .votes
                    .insert(label.into(), (Choice::For(contest_identity(1)), 1));
            }
        }
        VotingFixture::EmptyContests | VotingFixture::ContestsError => {}
        VotingFixture::VoteFlow | VotingFixture::OutcomesMixed | VotingFixture::ContestEnded => {
            if index == 1 {
                votes
                    .votes
                    .insert("nakam0t0-dev".into(), (Choice::Abstain, 2));
            } else if index == 2 {
                votes.votes.insert("nakam0t0-dev".into(), (Choice::Lock, 3));
            } else if index == 3 {
                votes
                    .votes
                    .insert("nakam0t0-dev".into(), (Choice::For(contest_identity(1)), 1));
            } else if index == 6 {
                votes
                    .votes
                    .insert("nakam0t0-dev".into(), (Choice::For(contest_identity(2)), 1));
            } else if index == 7 {
                votes.unresolved.insert("nakam0t0-dev".into());
            } else if index == 8 {
                votes.key_refused = true;
            } else if index >= 34 {
                votes
                    .votes
                    .insert("nakam0t0-dev".into(), (Choice::For(contest_identity(1)), 4));
            }
        }
        VotingFixture::NoNodes => {
            if index <= 30 {
                votes
                    .votes
                    .insert("nakam0t0-dev".into(), (Choice::For(contest_identity(1)), 1));
            } else if index <= 32 {
                votes.unresolved.insert("nakam0t0-dev".into());
            } else {
                votes.key_refused = true;
            }
        }
    }
    Some(votes)
}

/// The planned outcome of one node in the mixed-outcome fixture.
pub fn fixture_outcome(
    fixture: VotingFixture,
    index: Option<usize>,
) -> Option<evolite_api::voting::Outcome> {
    use evolite_api::voting::{NotSent, Outcome, Readiness};
    if fixture != VotingFixture::OutcomesMixed {
        return None;
    }
    let index = index?;
    Some(match index {
        0..=5 | 9..=28 => Outcome::Counted,
        29 | 30 => Outcome::Unclear,
        31 => Outcome::NotSent(NotSent::Readiness(Readiness::SameChoice)),
        32 => Outcome::NotSent(NotSent::Readiness(Readiness::NoVotesLeft)),
        33 => Outcome::Rejected { code: 40304 },
        _ => return None,
    })
}

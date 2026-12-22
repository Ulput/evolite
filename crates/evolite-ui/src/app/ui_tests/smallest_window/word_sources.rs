//! Additional startup sources for the resized word sweep. Other suites keep their own registry.
use super::*;
use evolite_api::{DoneWhat, Event};

/// The fixture creates a fresh app per preset. Count delivered answers which are otherwise
/// only represented by an older snapshot, or have no persistent field on the receiving page.
#[derive(Default)]
pub(in crate::app) struct WordReplies {
    budgets: usize,
    pub(in crate::app) token_search_requested: bool,
    saw_platform_update: bool,
    keys: bool,
    tax: bool,
    quiz: bool,
    new_phrase: bool,
    phrase_accepted: bool,
    collections: bool,
}

impl WordReplies {
    pub(in crate::app) fn delivered(&mut self, event: &Event) {
        match event {
            Event::Snapshot(s)
                if s.sync.platform
                    == [
                        evolite_api::PlatformWork::Identities,
                        evolite_api::PlatformWork::Tokens,
                    ] =>
            {
                self.saw_platform_update = true
            }
            Event::Done {
                what: DoneWhat::AppBudgets,
                ..
            } => self.budgets += 1,
            Event::Done {
                what: DoneWhat::KeysRead,
                ..
            } => self.keys = true,
            Event::Done {
                what: DoneWhat::TaxCategory,
                ..
            } => self.tax = true,
            Event::NewPhrase(_) => self.new_phrase = true,
            Event::PhraseAccepted(_) => self.phrase_accepted = true,
            Event::PhraseCheck(_) => self.quiz = true,
            Event::Workshop {
                ask: evolite_api::workshop::WorkshopAsk::Collections,
                ..
            } => self.collections = true,
            _ => {}
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum Read {
    Snapshot,
    Onboarding,
    Start,
    Tax,
    Budget,
    Contact,
    Collection,
    Token,
    TokenPage,
    Identity,
    Keys,
    Creation,
    Payment,
    Many,
    Mixed,
    Pool,
    Workshop,
    Quiz,
    Link,
    WalletStart,
    FixedSnapshot,
    SeededSearch,
    SeededOperation,
    History,
    MixedLock,
}

pub(super) fn opening(preset: &crate::presets::Preset) -> Option<(Read, Option<&'static str>)> {
    use crate::presets::Open::*;

    if matches!(preset.open, Create | Verify | Password | Restore) {
        return Some((Read::Onboarding, None));
    }
    match preset.open {
        Creating => return Some((Read::SeededOperation, Some("create-identity-steps"))),
        Shield => return Some((Read::SeededOperation, Some("shield-dialog"))),
        FundAddressSteps => return Some((Read::SeededOperation, Some("fund-address-steps"))),
        FundAddressResume | FundAddressRecovered => {
            return Some((Read::SeededOperation, Some("fund-address-resume")));
        }
        OverviewSyncing
        | SendSyncing
        | TopUpStopped
        | IdentityEmptyUnfinished
        | CreateIdentityUnfinished
        | TopUpAwaiting
        | CreateIdentityPoolConnecting
        | CreateIdentityPoolChecking
        | CreateIdentityPoolNotDelivered => return Some((Read::SeededOperation, None)),
        Unlock | UnlockWarn | UnlockWaitEnd => return Some((Read::WalletStart, None)),
        SyncPlatformShort => return Some((Read::FixedSnapshot, None)),
        SyncStale30 | SyncStale60 | CreateIdentityPoolOff | CreateIdentityPoolRefused => {
            return Some((Read::FixedSnapshot, None));
        }
        CreateIdentityPoolRefund => return Some((Read::FixedSnapshot, Some("shield-refund"))),
        TokensFirstSearch | TokensFirstCount | TokensBalances | TokensAgain
        | TokensNoNetworkFirst | TokensNoNetwork => {
            return Some((Read::SeededSearch, None));
        }
        Connect => return Some((Read::Link, Some("app-connect-v2"))),
        RefusedV1 | RefusedStale | RefusedMainnet => {
            return Some((Read::Link, Some("app-link-refused")));
        }
        Dashpay | WalletAdd | WalletUnlock => return Some((Read::WalletStart, None)),
        Forgot => return Some((Read::WalletStart, Some("delete-wallet"))),
        ActivityNotesUnreadable | ContactsChannelBroken => {
            return Some((Read::FixedSnapshot, None));
        }
        ActivityCardStuck => return Some((Read::FixedSnapshot, Some("activity-card"))),
        _ => {}
    }
    if !matches!(preset.startup, crate::presets::Startup::Screen)
        || preset.data.is_some_and(|s| s.stall.is_some())
    {
        return None;
    }
    screen_opening(preset.open)
}

fn screen_opening(open: crate::presets::Open) -> Option<(Read, Option<&'static str>)> {
    use crate::presets::Open::*;
    Some(match open {
        Welcome | WelcomeOther | FirstRunMode | Elsewhere | Probe => (Read::Start, None),
        Phrase => (Read::Snapshot, Some("phrase-dialog")),
        OverviewMixedUnchecked | FundAddressUnfinished | FundAddressDone | AddressBookSetAside => {
            (Read::Snapshot, None)
        }
        FundAddress | FundAddressReview => (Read::Snapshot, Some("fund-address")),
        ActivityTokens => (Read::History, None),
        TokensNotRead | TokensNewer | TokensRefreshFailed => (Read::FixedSnapshot, None),
        ActivityCardTaxTransfer | ActivityCardTaxReceived => (Read::Tax, Some("activity-card")),
        ActivityCardTaxExplainer => (Read::Tax, Some("tax-explainer")),
        Apps | AppsSetAside | AppsDisconnected => (Read::Budget, None),
        AppsRenew => (Read::Budget, Some("app-renew")),
        AppsDisconnect => (Read::Budget, Some("app-disconnect")),
        AppsRemove => (Read::Budget, Some("app-remove")),
        ActivityContacts => (Read::Snapshot, None),
        ContactsPrivate
        | ContactsLegacyReply
        | ContactsLegacyBlocked
        | ContactsAdopted
        | ContactsUnsupported
        | ContactsDisconnected
        | ContactsUnfunded
        | ContactsRestoring
        | ContactsRestoreFailed
        | ContactsUnread
        | ContactsUnsaved
        | ContactsMissingKeys
        | ContactsMismatch
        | ContactsNetwork
        | ContactsUnresolved
        | ContactsPending
        | ContactsChannels
        | ContactsLegacy
        | Contacts
        | ContactsSetAside
        | ContactsNoDecryption
        | ContactsNoEncryption => (Read::Contact, None),
        ContactProfile => (Read::Contact, Some("contact-profile")),
        MyQr => (Read::Contact, Some("my-qr")),
        ContactAccept => (Read::Contact, Some("accept-contact")),
        ContactResend => (Read::Contact, Some("resend")),
        AddContact => (Read::Contact, Some("add-contact")),
        Collection | CollectionPin | CollectionIdentitiesLong => (Read::Collection, None),
        CollectionPinGive => (Read::Collection, Some("workshop-give")),
        CollectionPinReprice => (Read::Collection, Some("workshop-reprice")),
        CollectionPinUnprice => (Read::Collection, Some("workshop-unprice")),
        Gift => (Read::Collection, Some("gift-dialog")),
        Tokens | TokensIdentitiesLong | TokensEmpty | TokensAllHidden | TokensMainnet => {
            (Read::Token, None)
        }
        TokensSend | TokensSendAddress | TokensSendMore | TokensSendCredits | TokensSendUnknown
        | TokensReview => (Read::Token, Some("token-send")),
        TokensAdd | TokensAddOne | TokensAddMany | TokensAddHidden | TokensAddNone => {
            (Read::Token, Some("token-add"))
        }
        TokensClaim | TokensClaimUnknown => (Read::Token, Some("token-claim")),
        TokensBuy | TokensBuyChanged => (Read::Token, Some("token-buy")),
        TokensPage | TokensPageDestroy => (Read::TokenPage, None),
        TokensNames | TokensMint | TokensBurn | TokensDestroy | TokensSuspend | TokensPrice
        | TokensSetting => (Read::TokenPage, Some("token-issuer")),
        Identity | IdentityCreated | IdentityNoSignIn | IdentitiesLong | IdentityUnfinished
        | NamesContested | NamesSetAside | ContestLostHidden => (Read::Identity, None),
        ContestCard | ContestLost => (Read::Identity, Some("contest")),
        EditProfile | EditProfilePassword | EditProfileImgurPage => {
            (Read::Identity, Some("edit-profile"))
        }
        TopUp | TopUpBadAmount | TopUpManyCoins | TopUpNotFinal | TopUpPool => {
            (Read::Identity, Some("top-up"))
        }
        AddName | AddNameContested | AddNameReview | AddNameSent | AddNameFundRose => {
            (Read::Identity, Some("add-name"))
        }
        IdentityKeys
        | IdentityKeysForeign
        | IdentityKeysNoEncryption
        | IdentityKeysNoDecryption => (Read::Keys, None),
        KeyDisable | KeyReplaceMain | KeyReplaceDashpay | KeyAdd | KeyEnableDashpayForeign => {
            (Read::Keys, Some("key-change"))
        }
        CreateIdentity
        | CreateIdentityShort
        | CreateIdentityCore
        | CreateIdentityNameless
        | CreateIdentityUnchecked
        | CreateIdentityManyCoins
        | CreateIdentityPoolShort
        | CreateIdentityPool => (Read::Creation, None),
        CreateIdentityConfirm => (Read::Creation, Some("create-identity-confirm")),
        CreateIdentityPoolReview => (Read::Creation, Some("create-identity-pool")),
        Send
        | SendContact
        | SendNote
        | SendNoteLimit
        | SendCoinsName
        | SendFromAddress
        | AddressWithdrawWarning
        | AddressWithdrawForeign
        | AddressTopUp
        | AddressTopUpForeign
        | CoreToPlatformAddress
        | SendFundOwn
        | SendPoolUnread
        | SendPoolUnknown => (Read::Payment, None),
        SendConfirm | SendConfirmNote | SendConfirmLink | AddressConfirm => {
            (Read::Payment, Some("send-confirm"))
        }
        SendManyConfirm => (Read::Many, Some("send-many-confirm")),
        SendMixed | SendMixedName | SendMixedRefused => (Read::Mixed, None),
        SendMixedAgree | SendMixedConfirm | SendMixedChanged | SendMixedRefusedConfirm => {
            (Read::Mixed, Some("send-confirm"))
        }
        Shielded => (Read::Pool, None),
        ShieldMixed => (Read::MixedLock, Some("shield-dialog")),
        TopUpMixed => (Read::MixedLock, Some("top-up")),
        Shield | ShieldCore | ShieldUnfinished => (Read::Pool, Some("shield-dialog")),
        Unshield | UnshieldBadAmount | UnshieldIdentity => (Read::Pool, Some("unshield-dialog")),
        PoolAddress => (Read::Pool, Some("pool-address-dialog")),
        WorkshopNew | WorkshopCollection | WorkshopModel | WorkshopModelCopy
        | WorkshopModelPage | WorkshopSaleDone => (Read::Workshop, None),
        WorkshopReview => (Read::Workshop, Some("workshop-check-collection")),
        WorkshopModelReview => (Read::Workshop, Some("workshop-check-model")),
        WorkshopGive => (Read::Workshop, Some("workshop-give")),
        WorkshopIssue => (Read::Workshop, Some("workshop-issue")),
        WorkshopSell => (Read::Workshop, Some("workshop-sell")),
        WorkshopReprice => (Read::Workshop, Some("workshop-reprice")),
        WorkshopUnprice => (Read::Workshop, Some("workshop-unprice")),
        Workshop | WorkshopIdentitiesLong => (Read::Workshop, None),
        CheckPhrase => (Read::Quiz, Some("check-phrase")),
        _ => return None,
    })
}

impl Read {
    /// These real requests are unconditional in their fresh fixture. A missing reply
    /// should fail as such; an optional read may retain the prior timed observation.
    pub(super) fn required(self, preset: &str) -> bool {
        matches!(
            self,
            Self::Keys
                | Self::Budget
                | Self::Tax
                | Self::Quiz
                | Self::TokenPage
                | Self::Link
                | Self::SeededSearch
                | Self::SeededOperation
        ) || matches!(
            preset,
            "unlock"
                | "unlock-wait-end"
                | "unlock-warn"
                | "sync-stale-30"
                | "sync-stale-60"
                | "create-identity-pool-off"
                | "create-identity-pool-refused"
                | "create-identity-pool-refund"
                | "tokens-add-one"
                | "tokens-add-many"
                | "tokens-add-none"
                | "tokens-add-hidden"
                | "tokens-review"
                | "tokens-send-unknown"
        )
    }

    /// Optional forms can render a cached value while an actual read is in flight.
    /// Keep a timed observation for unclassified states, but always deliver issued reads.
    pub(super) fn pending(self, app: &App, preset: &str) -> bool {
        let send = &app.send;
        match self {
            Self::Contact => app.contacts.read_asked.is_some(),
            Self::Workshop => {
                let has_identity = app
                    .snapshot
                    .as_ref()
                    .and_then(|s| s.wallet.as_ref())
                    .is_some_and(|w| w.identity.is_some());
                (has_identity && !app.word_replies.collections) || app.workshop.word_read_pending()
            }
            Self::Identity => {
                (app.identity.keys_read_for.is_some() && !app.word_replies.keys)
                    || app
                        .identity
                        .adding_name
                        .as_ref()
                        .is_some_and(|f| !f.asked.is_empty() && f.check.is_none())
            }
            Self::Onboarding => preset != "restore" && !app.word_replies.new_phrase,
            Self::Payment => {
                (send.coins.ask > 0 && send.coins.answered_ask != Some(send.coins.ask))
                    || (send.asked == send.recipient.trim()
                        && !send.asked.is_empty()
                        && send.resolution.is_none())
                    || (send
                        .word_route
                        .is_some_and(|(_, typed_address)| typed_address)
                        && send.previewed == send.recipient.trim()
                        && send.preview.is_none())
            }
            Self::WalletStart => preset == "dashpay" && !app.word_replies.phrase_accepted,
            Self::Mixed => send.mixed.asked.is_some() && send.mixed.quote.is_none(),
            Self::Creation => {
                !app.create_identity.asked.is_empty() && app.create_identity.check.is_none()
            }
            Self::Pool => app.pool.mixed.waiting(),
            _ => false,
        }
    }

    pub(super) fn needs_wallet(self) -> bool {
        !matches!(self, Self::Onboarding | Self::Start | Self::WalletStart)
    }

    pub(super) fn ready(self, app: &App, preset: &str, dialog: Option<&str>) -> bool {
        use evolite_api::tokens::SearchState;
        match self {
            Self::Start => return app.snapshot.is_some(),
            Self::WalletStart => return Self::wallet_start_ready(app, preset),
            Self::Onboarding => return Self::onboarding_ready(app, preset),
            _ => {}
        }
        let Some(wallet) = app.snapshot.as_ref().and_then(|s| s.wallet.as_ref()) else {
            return false;
        };
        let identity = wallet.identity.as_ref();
        let send = &app.send;
        let form = &app.create_identity;
        let token_idle = matches!(
            wallet.tokens.search.state,
            SearchState::Idle | SearchState::Off
        );
        let token_form = || {
            dialog
                .is_none_or(|name| super::super::dialog_scroll::known_open_form(app, preset, name))
        };
        match self {
            Self::Onboarding | Self::Start | Self::WalletStart => unreachable!(),
            Self::Link => {
                (app.requests.open.is_some()
                    || app.requests.refused.is_some()
                    || app.requests.link_error.is_some())
                    && Self::Budget.ready(app, preset, None)
            }
            Self::History => {
                app.history.tokens_open
                    && app.history.filters.layer == crate::screens::activity_filters::TOKENS_LAYER
            }
            Self::SeededSearch => Self::seeded_search_ready(app, wallet, preset),
            Self::SeededOperation if app.core.started_operation.get() => false,
            Self::SeededOperation => Self::seeded_operation_ready(app, wallet, preset),
            Self::FixedSnapshot => Self::fixed_snapshot_ready(app, wallet, preset, dialog),
            Self::MixedLock => Self::mixed_lock_ready(app, preset),
            Self::Snapshot => true,
            Self::Tax => app.word_replies.tax,
            Self::Budget => {
                let active = wallet.apps.iter().filter(|a| a.disconnected_at.is_none());
                active
                    .clone()
                    .all(|a| app.requests.budgets_asked.contains_key(&a.id))
                    && app.word_replies.budgets >= active.count()
                    && app.requests.preset.is_none()
            }
            Self::Contact => {
                identity.is_some()
                    && app.contacts.read_asked.is_none()
                    && app
                        .contacts
                        .adding
                        .as_ref()
                        .is_none_or(|a| a.name.is_empty() || a.resolution.is_some())
                    && app
                        .contacts
                        .profile
                        .as_ref()
                        .is_none_or(|id| wallet.contacts.iter().any(|c| &c.identity_id == id))
            }
            Self::Collection => {
                matches!(wallet.nfts_status, evolite_api::NftsStatus::Ready)
                    && app.collection.preset_pin.is_none()
                    && (preset != "collection-pin"
                        || wallet
                            .nfts
                            .get(app.collection.selected)
                            .is_some_and(|n| n.id == "demo-pin-1"))
                    && app
                        .collection
                        .series
                        .as_ref()
                        .is_none_or(|s| s.word_plan_ready())
            }
            Self::Token => token_idle && token_form(),
            Self::TokenPage => {
                app.tokens.page.as_ref().is_some_and(|p| {
                    wallet
                        .tokens
                        .page
                        .as_ref()
                        .is_some_and(|read| read.token_id == p.token_id)
                }) && token_form()
            }
            Self::Identity => {
                identity.is_some_and(|id| app.identity.keys_read_for.as_ref() == Some(&id.id))
                    && app.word_replies.keys
                    && (preset != "identity-created"
                        || matches!(&app.identity.created,Some(crate::screens::identity::Created::Shown(who)) if identity.is_some_and(|id| &id.id==who)))
                    && !app.identity.forms_wait
                    && dialog.is_none_or(|name| {
                        name == "contest"
                            || super::super::dialog_scroll::known_open_form(app, preset, name)
                    })
            }
            Self::Keys => identity.is_some() && app.word_replies.keys,
            Self::Creation => {
                !form.flow.waiting()
                    && !form.pool.mixed.waiting()
                    && (form.name.is_empty() || (form.asked == form.name && form.check.is_some()))
            }
            Self::Payment => {
                let to = send.recipient.trim();
                let inputs = send.coins.ask == 0 || send.coins.answered_ask == Some(send.coins.ask);
                let name = !to.starts_with('@') || (send.asked == to && send.resolution.is_some());
                let Some((source, typed_address)) = send.word_route else {
                    return false;
                };
                let preview = typed_address
                    || (send.confirming
                        && (source == evolite_api::Source::Core
                            || (source == evolite_api::Source::Mixed && to.starts_with('@'))));
                inputs && name && (!preview || (send.previewed == to && send.preview.is_some()))
            }
            Self::Many => send
                .many
                .as_ref()
                .is_some_and(|m| m.rows.iter().all(|r| m.previews.contains_key(&r.to))),
            Self::Mixed => {
                send.mixed.asked.as_ref().is_some_and(|(to, amount)| {
                    to == send.recipient.trim()
                        && Some(*amount) == crate::format::parse_amount(&send.amount)
                }) && send.mixed.quote.is_some()
            }
            Self::Pool => {
                !app.pool.flow.waiting() && app.pool.progress.is_none() && !app.pool.mixed.waiting()
            }
            Self::Workshop => {
                app.word_replies.collections
                    && app
                        .workshop
                        .word_page_ready(identity.map(|i| i.id.as_str()))
                    && wallet.own_collections == evolite_api::workshop::OwnSearch::Done
            }
            Self::Quiz => app.word_replies.quiz,
        }
    }

    fn wallet_start_ready(app: &App, preset: &str) -> bool {
        let Some(s) = app.snapshot.as_ref() else {
            return false;
        };
        match preset {
            "unlock" | "unlock-warn" | "unlock-wait-end" => {
                app.dev.preset_forgot
                    && s.wallets.len() == 1
                    && s.wallets.iter().any(|w| {
                        w.open
                            && w.wait_until.is_none()
                            && w.wrong_tries
                                == match preset {
                                    "unlock" => 0,
                                    "unlock-warn" => 4,
                                    _ => 5,
                                }
                    })
            }
            "wallet-add" => {
                s.adding_wallet
                    && s.vault == evolite_api::VaultState::NoWallet
                    && app.adding.is_none()
            }
            "wallet-unlock" | "forgot" => {
                app.dev.preset_forgot && (app.unlock.forgot.is_some() == (preset == "forgot"))
            }
            "dashpay" => {
                app.word_replies.phrase_accepted
                    && app
                        .onboarding
                        .as_ref()
                        .is_some_and(|o| o.step == crate::screens::onboarding::Step::Found)
            }
            _ => false,
        }
    }

    fn onboarding_ready(app: &App, preset: &str) -> bool {
        use crate::screens::onboarding::Step;
        app.onboarding.as_ref().is_some_and(|o| {
            matches!((preset, o.step), ("restore", Step::Restore))
                || (app.word_replies.new_phrase
                    && matches!(
                        (preset, o.step),
                        ("create", Step::Phrase)
                            | ("verify", Step::Verify)
                            | ("password", Step::Password)
                    ))
        })
    }

    fn seeded_search_ready(app: &App, wallet: &evolite_api::Wallet, preset: &str) -> bool {
        use evolite_api::tokens::{SearchStage, SearchState};
        // A seeded search is a frozen demo snapshot. Only an actual FindMyTokens
        // command starts the worker clock; do not mistake its old snapshot for the result.
        assert!(
            !app.word_replies.token_search_requested,
            "{preset}: the fixture unexpectedly requested a live token search"
        );
        let search = &wallet.tokens.search;
        let offline = matches!(preset, "tokens-no-network-first" | "tokens-no-network");
        let balances = preset == "tokens-balances";
        let unknown_total = matches!(preset, "tokens-first-count" | "tokens-no-network-first");
        let again = preset == "tokens-again";
        let has_eta = matches!(preset, "tokens-first-search" | "tokens-again");
        search.state
            == if offline {
                SearchState::NoNetwork
            } else {
                SearchState::Running
            }
            && search.stage
                == if balances {
                    SearchStage::Balances { identity: 3, of: 8 }
                } else {
                    SearchStage::Contracts
                }
            && search.checked == if balances { 4_175 } else { 1_840 }
            && search.total == (!unknown_total).then_some(4_175)
            && search.left_secs == has_eta.then_some(60)
            && !search.failed
            && search.done.is_some() == again
            && wallet.tokens.rows.is_empty() != again
    }

    fn seeded_operation_ready(app: &App, wallet: &evolite_api::Wallet, preset: &str) -> bool {
        let form = &app.create_identity;
        match preset {
            "overview-syncing" | "send-syncing" => {
                let sync = &app.snapshot.as_ref().expect("wallet snapshot").sync;
                sync.stage == evolite_api::SyncStage::Filters
                    && sync.progress == Some(0.58)
                    && !sync.chainlocked
                    && (preset != "send-syncing" || Self::Payment.ready(app, preset, None))
            }
            "creating" => form.waiting() && form.step == Some(2),
            "shield" => app.pool.shielding && app.pool.progress == Some(0.42),
            "identity-empty-unfinished" | "create-identity-unfinished" => {
                wallet.unfinished_identity.as_ref().is_some_and(|p| {
                    p.locked == Some(31_000_000) && p.identity.is_none() && p.name.is_none()
                }) && (preset != "identity-empty-unfinished"
                    || (wallet.identity.is_none()
                        && wallet.identities.is_empty()
                        && wallet.identity_search == evolite_api::IdentitySearch::Done))
            }
            "top-up-stopped" | "top-up-awaiting" => {
                wallet.unfinished_top_up.as_ref().is_some_and(|p| {
                    p.locked == 50_000_000 && p.awaiting_chain_lock == (preset == "top-up-awaiting")
                })
            }
            "fund-address-steps" | "fund-address-resume" | "fund-address-recovered" => {
                let state = &app.fund_address;
                wallet.unfinished_address_top_up.as_ref().is_some_and(|p| {
                    p.holds_back
                        && p.locked == 10_012_000
                        && (p.address != wallet.platform_address)
                            == (preset == "fund-address-recovered")
                }) && if preset == "fund-address-steps" {
                    state.steps_open
                        && state.flow.waiting_ask() == Some(0)
                        && state.flow.signed() == Some(&10_000_000)
                } else {
                    state.resume_open
                }
            }
            "create-identity-pool-connecting" => {
                wallet.pool.connecting
                    && wallet.pool.checked_at.is_none()
                    && Self::Creation.ready(app, preset, None)
            }
            "create-identity-pool-checking" | "create-identity-pool-not-delivered" => {
                wallet.unfinished_pool_identity.as_ref().is_some_and(|p| {
                    p.exit == 3_000_000
                        && p.refused.is_none()
                        && p.not_delivered == (preset == "create-identity-pool-not-delivered")
                }) && Self::Creation.ready(app, preset, None)
            }
            _ => false,
        }
    }

    fn fixed_snapshot_ready(
        app: &App,
        wallet: &evolite_api::Wallet,
        preset: &str,
        dialog: Option<&str>,
    ) -> bool {
        use evolite_api::tokens::SearchState;
        match preset {
            // The short update really clears on a later worker tick. A still-open stage takes the old observation.
            "sync-platform-short" => {
                app.word_replies.saw_platform_update
                    && app
                        .snapshot
                        .as_ref()
                        .is_some_and(|s| s.sync.platform.is_empty())
            }
            "sync-stale-30" | "sync-stale-60" => app.snapshot.as_ref().is_some_and(|s| {
                s.sync.stale_minutes == Some(if preset == "sync-stale-30" { 34 } else { 125 })
            }),
            "create-identity-pool-off"
            | "create-identity-pool-refused"
            | "create-identity-pool-refund" => {
                Self::Creation.ready(app, preset, dialog)
                    && if preset == "create-identity-pool-off" {
                        wallet.pool.address.is_none() && !wallet.pool.connecting
                    } else {
                        wallet
                            .unfinished_pool_identity
                            .as_ref()
                            .is_some_and(|p| p.refused.is_some() && !p.not_delivered)
                    }
            }
            "activity-notes-unreadable" => wallet.notes_error.is_some(),
            "activity-card-stuck" => wallet
                .activity
                .iter()
                .any(|a| a.id == 3 && a.detail.as_ref().is_some_and(|d| d.resendable)),
            "contacts-channel-broken" => {
                wallet.contacts.iter().any(|c| c.channel_broken)
                    && Self::Contact.ready(app, preset, None)
            }
            "tokens-not-read" | "tokens-newer" | "tokens-refresh-failed" => {
                use evolite_api::tokens::SearchFailure;
                let search = &wallet.tokens.search;
                matches!(search.state, SearchState::NoNetwork)
                    && (search.failed
                        || matches!(
                            search.failure,
                            SearchFailure::NotRead | SearchFailure::NewerProtocol { .. }
                        ))
            }
            _ => false,
        }
    }

    fn mixed_lock_ready(app: &App, preset: &str) -> bool {
        let ready = |plan: &crate::screens::mixed_lock::MixedLock, to, amount: &str| {
            !plan.waiting()
                && crate::format::parse_amount(amount)
                    .is_some_and(|v| plan.quote_for(to, v).is_some())
        };
        match preset {
            "shield-mixed" => {
                app.pool.from_mixed
                    && ready(
                        &app.pool.mixed,
                        evolite_api::MixedTo::Pool,
                        &app.pool.amount,
                    )
            }
            "top-up-mixed" => {
                app.word_replies.keys
                    && app
                        .identity
                        .top_up
                        .as_ref()
                        .is_some_and(|f| ready(&f.mixed, evolite_api::MixedTo::TopUp, &f.amount))
            }
            _ => false,
        }
    }
}

/// Check the same required source as the word sweep, before any timed fallback.
#[test]
fn interrupted_creation_presets_require_their_current_snapshot() {
    for preset in ["identity-empty-unfinished", "create-identity-unfinished"] {
        let definition = crate::presets::named(preset).expect("registered preset");
        let (read, dialog) = opening(definition).expect("word sweep source");
        assert!(matches!(read, Read::SeededOperation) && read.required(preset));
        let (_turn, mut kit) = demo_app(preset, "en");
        let ready = |k: &Kit| read.ready(k.state(), preset, dialog);
        assert!(ready(&kit), "{preset}: the original snapshot must be ready");

        // Change just one field at a time, without a frame that could replace the snapshot.
        let mut rejects = |change: fn(&mut evolite_api::Wallet)| {
            let snapshot = kit.state().snapshot.clone();
            let wallet = kit
                .state_mut()
                .snapshot
                .as_mut()
                .unwrap()
                .wallet
                .as_mut()
                .unwrap();
            change(wallet);
            assert!(!ready(&kit), "{preset}: accepted an unrelated snapshot");
            kit.state_mut().snapshot = snapshot;
        };
        rejects(|w| w.unfinished_identity = None);
        rejects(|w| w.unfinished_identity.as_mut().unwrap().locked = Some(30_999_999));
        rejects(|w| w.unfinished_identity.as_mut().unwrap().identity = Some("made".into()));
        rejects(|w| w.unfinished_identity.as_mut().unwrap().name = Some("alice".into()));
        if preset == "identity-empty-unfinished" {
            rejects(|w| w.identity_search = evolite_api::IdentitySearch::Searching);
            rejects(|w| w.identities.push(evolite_api::IdentityChoice::default()));
        }
    }
}

//! (QA: the pool's row read out as «Пришло privately…»), the whole class (TEAM.md §8d,
//! QA 6): no name a screen reader is given in ru or uk carries a word of the English interface —
//! on every screen a preset opens. A word of the English interface is one of the words of the
//! catalog's keys (`_keys.json`); the names that stay in Latin everywhere (Dash, Core, Platform,
//! InstantSend …) and the demo's own data (names, labels) are not counted.

use super::*;
use crate::presets::STATIC_NAMES as NAMES;
use std::collections::{BTreeSet, HashMap};

/// Words that stay in Latin in every language — names, not words of the interface. Each group
/// says why; nothing the interface says in words is here («app», «pool», «connect» are
/// translated, and a Latin one is a fault the test must see).
const LATIN: &[&str] = &[
    // The product and the network's own names (the glossary keeps them in Latin).
    "dash",
    "core",
    "platform",
    "evolite",
    "evolution",
    "dashpay",
    "dpns",
    "testnet",
    "mainnet",
    "devnet",
    "regtest",
    "orchard",
    // Protocol names a translation keeps: InstantSend, ChainLock, CoinJoin, the asset lock in
    // brackets («перевод в Platform (asset lock)»), BIP/DIP, a spork.
    "instantsend",
    "instantlock",
    "chainlock",
    "coinjoin",
    "asset",
    "lock",
    "bip",
    "dip",
    "spork",
    // The masternode's protocol identifier, read out as it is named on the network.
    "protxhash",
    // Dash Core config directives: a file's path and a field name, kept in Latin inside a
    // translated instruction.
    "cookie",
    "rpcuser",
    // Apps and services by name.
    "jembe",
    "yappr",
    "imgur",
    "github",
    "android",
    "windows",
    "macos",
    "linux",
    // Formats, schemes and crypto names, written as they are.
    "nft",
    "nfts",
    "glb",
    "svg",
    "png",
    "jpg",
    "json",
    "pdf",
    "csv",
    "url",
    "uri",
    "https",
    "http",
    "com",
    "spv",
    "ecdsa",
    "bls",
    "xpub",
    "argon",
    "aes",
    "gcm",
    "sqlite",
    "txid",
    "hex",
    // Currency codes, and the units' codes next to an amount and on the unit switch («DASH»,
    // «mDASH», «duffs» — as `i18n::isolate_amounts` takes them; a sentence that names the unit
    // translates it: «даффов за кБ»).
    "usd",
    "eur",
    "duffs",
];

/// Phrases that are names whole: a product's («App Connect») and the demo's people, wallets and
/// labels — taken out of a label before it is read.
const NAMED_PHRASES: &[&str] = &[
    "App Connect",
    "Main",
    "Savings",
    "Travel",
    "Evo Coffee",
    "Workshop rent",
    "Alice Payments",
    "Exchange · withdrawal",
    // The budget demo's proposal names: a label a reader hears as written.
    "community-tools",
    "website-localization",
];

/// The demo's people, by name: in a contact's line, never translated.
const DEMO_PEOPLE: &[&str] = &[
    "alice", "chen", "bob", "kate", "carol", "diaz", "satoshi", "nakamoto", "werner", "alina",
];

/// The words of the English interface, lowercased, three letters or more.
fn interface_key_words() -> BTreeSet<String> {
    let keys: Vec<String> =
        serde_json::from_str(include_str!("../../../locales/_keys.json")).expect("the keys");
    let latin: BTreeSet<&str> = LATIN.iter().copied().collect();
    keys.iter()
        .flat_map(|k| {
            k.split(|c: char| !c.is_ascii_alphabetic())
                .map(str::to_lowercase)
                .collect::<Vec<_>>()
        })
        .filter(|w| w.len() >= 3 && !latin.contains(w.as_str()))
        .collect()
}

/// The demo's own words — NFTs, tokens, a wallet, a language's own name — taken out of a label
/// before it is read: a person's data is never translated.
const DEMO_PHRASES: &[&str] = &[
    "Coffin Dance",
    "Teddy",
    "Web Shot",
    "Tests with Bob",
    "Workshop Hours",
    "Garden Points",
    "Evo Shares",
    "Seasons of the city",
    // W10's demo pin and the demo token: names (the pin's description, a catalog key,
    // makes «pin» and «meetup» words of the interface).
    "Orange pin",
    "Meetup Ticket",
    "English",
];

/// A label's words depend on its text and catalog. Preserve the preset when reporting each hit.
fn spoken_findings(raw: &str, words: &BTreeSet<String>) -> Vec<String> {
    let mut findings = Vec::new();
    // Any space as a space, the direction marks of a person's words (`own`) out: a
    // name is found as it is written («Evo\u{a0}Coffee» is «Evo Coffee»).
    let mut label: String = raw
        .chars()
        .filter(|c| !matches!(c, '\u{2068}' | '\u{2069}'))
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .collect();
    for phrase in DEMO_PHRASES.iter().chain(NAMED_PHRASES) {
        label = label.replace(phrase, "");
    }
    // Latin words only, outside any longer token (an address, an id, a URL).
    for token in label.split(|c: char| c.is_whitespace()) {
        if token.chars().any(|c| c.is_ascii_digit()) || token.contains('@') {
            continue;
        }
        for w in token.split(|c: char| !c.is_ascii_alphabetic()) {
            // A word in capitals is a protocol's (HIGH, MASTER, WIF, DAPI), not a
            // sentence's.
            if w.len() > 1 && w.chars().all(|c| c.is_ascii_uppercase()) {
                continue;
            }
            let w = w.to_lowercase();
            if DEMO_PEOPLE.contains(&w.as_str()) {
                continue;
            }
            if words.contains(&w) {
                findings.push(format!("«{w}» in «{label}»"));
            }
        }
    }
    findings
}

struct LocalizedFrames {
    words: BTreeSet<String>,
    label_findings: HashMap<String, Vec<String>>,
    spoken: BTreeSet<String>,
    painted: BTreeSet<String>,
}

impl LocalizedFrames {
    fn new() -> Self {
        Self {
            words: interface_key_words(),
            label_findings: HashMap::new(),
            spoken: BTreeSet::new(),
            painted: BTreeSet::new(),
        }
    }

    fn check(&mut self, kit: &Kit, preset: &str) {
        for label in kit
            .query_all_by(|_| true)
            .filter_map(|n| n.accesskit_node().label())
        {
            let findings = self
                .label_findings
                .entry(label)
                .or_insert_with_key(|raw| spoken_findings(raw, &self.words));
            for finding in findings.iter() {
                self.spoken.insert(format!("{preset}: {finding}"));
            }
        }
        for text in painted_texts(kit).into_iter().filter(|t| latin_identity(t)) {
            self.painted.insert(format!("{preset}: «{text}»"));
        }
    }

    fn failures(self, lang: &str) -> Vec<String> {
        if self.spoken.is_empty() && self.painted.is_empty() {
            return Vec::new();
        }
        let examples =
            |hits: BTreeSet<String>| hits.into_iter().take(40).collect::<Vec<_>>().join("\n");
        vec![format!(
            "{lang}: English interface words in spoken labels:\n{}\nLatin identity in painted text:\n{}",
            examples(self.spoken),
            examples(self.painted)
        )]
    }
}

// These startup paths draw directly from the demo's first wallet snapshot and synchronous
// preset state. Activity's token history, tax writes, and Settings' phrase reads are separate.
#[derive(Clone, Copy, Debug)]
pub(super) enum LocalizationStartup {
    Snapshot,
    SendCoins,
    AddressPreview,
    ReceiveCoins,
    Timed,
}

pub(super) fn localization_startup(preset: &str) -> (LocalizationStartup, Option<&'static str>) {
    use crate::presets::Open::*;
    use LocalizationStartup::{AddressPreview, ReceiveCoins, Snapshot, Timed};
    let Some(p) = crate::presets::named(preset) else {
        return (Timed, None);
    };
    if !matches!(p.startup, crate::presets::Startup::Screen)
        || p.data.is_some_and(|s| s.stall.is_some())
    {
        return (Timed, None);
    }
    match p.open {
        NoIdentityContacts
        | NoIdentityTokens
        | NoIdentityCollection
        | NoIdentityWorkshop
        | NoIdentityApps
        | NoIdentityIdentity
        | SendBook
        | SendQrError
        | SendDone
        | Overview
        | OverviewAdvanced
        | Hidden
        | Units
        | Remind
        | WalletMenu
        | OverviewMixed
        | OverviewCoinsMany
        | OverviewMixing
        | OverviewSetAside
        | BackupSetAside
        | Activity
        | ActivityFilters
        | ActivityFiltersEmpty
        | ActivityLongNote
        | ActivityFeeUnknown
        | ActivityNotes
        | ActivitySearchNote
        | ActivityNotesUnreadable
        | HistorySetAside
        | TopUpsSetAside
        | ActivityMixed
        | ActivityMixing
        | ActivityMixingAdvanced
        | ActivityFiat
        | ActivityApps
        | Settings
        | Appearance
        | AppearanceRate
        | Security
        | Backup
        | Notifications
        | Advanced
        | AdvancedWorkshop
        | OwnNode
        | About
        | Wallets
        | WalletMore => (Snapshot, None),
        ActivityCard
        | ActivityCardSelf
        | ActivityCardReceived
        | ActivityCardName
        | ActivityCardWithdrawalWaiting
        | ActivityCardWithdrawalPaid
        | ActivityCardPayout
        | ActivityCardLockNotAdded
        | ActivityCardShield
        | ActivityCardOld
        | ActivityCardPoolSent
        | ActivityCardPoolReceived
        | ActivityCardTopUp
        | ActivityCardLockUsed
        | ActivityCardLockPartly
        | ActivityCardLockNotReceived
        | ActivityCardLockUnknown
        | ActivityCardLongTitle
        | ActivityCardNote
        | ActivityCardAddNote
        | ActivityCardNoteEdit
        | ActivityCardNoteError
        | ActivityCardTaxError
        | ActivityMixingCard
        | ActivityCardFiat
        | ActivityCardFiatOld => (Snapshot, Some("activity-card")),
        WalletSwitch => (Snapshot, Some("switch-wallet")),
        ActivityMixingDay => (Snapshot, Some("mixing-day")),
        Report | ReportLetter => (Snapshot, Some("report")),
        Language => (Snapshot, Some("lang-picker")),
        WalletRename => (Snapshot, Some("rename-wallet")),
        NetworkSwitch => (Snapshot, Some("network-switch")),
        Nodes | NodesDapi => (Snapshot, Some("nodes-dialog")),
        Resync => (Snapshot, Some("resync")),
        ChangePassword => (Snapshot, Some("password-dialog")),
        Delete | DeleteNotes => (Snapshot, Some("delete-wallet")),
        CoinsManual | CoinsAuto | CoinsNotEnough | CoinsSpent | CoinsMixed | CoinsMixedRefused
        | CoinsMany => (LocalizationStartup::SendCoins, Some("send-coins")),
        SendCoins | SendCoinsChosen | SendCoinsMany => (LocalizationStartup::SendCoins, None),
        SendCoinsConfirm | SendConfirmTall => {
            (LocalizationStartup::SendCoins, Some("send-confirm"))
        }
        SendQrFilled | SendFiat | SendFiatStale | SendUnsignable | SendUnsignableShort => {
            (AddressPreview, None)
        }
        SendFiatConfirm | SendLookalike => (AddressPreview, Some("send-confirm")),
        Receive | ReceiveFiat | ReceiveEarlier => (ReceiveCoins, None),
        ReceiveEarlierAll | ReceiveEarlierSearch | ReceiveEarlierNone => {
            (ReceiveCoins, Some("receive-earlier"))
        }
        _ => (Timed, None),
    }
}

fn send_coins_frame(kit: &Kit, preset: &str, ask: u64) -> bool {
    let pick = &kit.state().send.coins;
    assert_eq!(pick.ask, ask, "{preset} replaced the startup request");
    let Some(result) = &pick.coins else {
        return false;
    };
    let coins = result
        .as_ref()
        .unwrap_or_else(|e| panic!("{preset} ListCoins refused: {e:?}"));
    let total = if matches!(preset, "coins-many" | "send-coins-many") {
        evolite_core::demo_coins::MANY_COINS
    } else {
        12
    };
    assert_eq!(coins.len(), total, "{preset} incomplete ListCoins reply");
    if !matches!(
        crate::presets::named(preset).unwrap().open,
        crate::presets::Open::CoinsManual
            | crate::presets::Open::CoinsAuto
            | crate::presets::Open::CoinsNotEnough
            | crate::presets::Open::CoinsSpent
            | crate::presets::Open::CoinsMixed
            | crate::presets::Open::CoinsMixedRefused
            | crate::presets::Open::CoinsMany
    ) {
        return !pick.dialog;
    }
    // The automatic mode shows its explanation instead of the list. Manual mode draws a
    // summary for the whole answer even when its rows are clipped by the scrolling viewport.
    if preset == "coins-auto" {
        return pick.dialog && !pick.manual;
    }
    let chosen = coins
        .iter()
        .filter(|c| pick.ticked.contains(&c.outpoint))
        .count()
        .to_string();
    let total = total.to_string();
    pick.dialog
        && pick.manual
        && painted_texts(kit).iter().any(|t| {
            let mut numbers = t
                .split(|c: char| !c.is_ascii_digit())
                .filter(|s| !s.is_empty());
            numbers.next() == Some(chosen.as_str()) && numbers.next() == Some(total.as_str())
        })
        && kit.query_all_by_role(Role::CheckBox).any(|n| {
            n.accesskit_node()
                .label()
                .is_some_and(|label| coins.iter().any(|coin| label.ends_with(&coin.address)))
        })
}

impl LocalizationStartup {
    /// A terminal result for this startup, independent of the words, clipping or geometry
    /// drawn from it. The localization and layout sweeps inspect the resulting frame separately.
    pub(super) fn answered(self, kit: &Kit, preset: &str, ask: u64) -> bool {
        let app = kit.state();
        let Some(snapshot) = &app.snapshot else {
            return false;
        };
        let settings = app.core_settings();
        if snapshot.fiat.as_ref().map(|rate| rate.currency.as_str()) != settings.currency
            || snapshot.update.is_some() != settings.updates
        {
            return false;
        }
        let preview = || {
            !app.send.recipient.is_empty()
                && app.send.previewed == app.send.recipient
                && app.send.preview.is_some()
        };
        match self {
            Self::Snapshot => snapshot
                .wallet
                .as_ref()
                .is_some_and(|w| !preset.starts_with("no-identity-") || w.identity.is_none()),
            Self::SendCoins => {
                ask > 0
                    && app.send.coins.ask == ask
                    && app.send.coins.answered_ask == Some(ask)
                    && preview()
            }
            Self::AddressPreview => preview(),
            Self::ReceiveCoins => app.receive.current_coins_answered(),
            Self::Timed => false,
        }
    }
}

fn check_localized_startup(kit: &mut Kit, preset: &str, lang: &str, frames: &mut LocalizedFrames) {
    use LocalizationStartup::*;
    let (source, dialog) = if matches!(lang, "ru" | "uk") {
        localization_startup(preset)
    } else {
        (Timed, None)
    };
    if matches!(source, Timed) {
        settled_preset(kit, preset, egui::vec2(1024., 768.));
    } else {
        let ask = kit.state().send.coins.ask;
        let ready = |k: &Kit| {
            if matches!(source, SendCoins) {
                assert!(ask > 0, "{preset} did not request its inputs");
                assert_eq!(
                    k.state().send.coins.ask,
                    ask,
                    "{preset} replaced the startup request"
                );
            }
            source.answered(k, preset, ask)
                && match source {
                    SendCoins => send_coins_frame(k, preset, ask),
                    ReceiveCoins => {
                        assert!(
                            k.state().receive.coins.is_some(),
                            "{preset} ListCoins refused"
                        );
                        true
                    }
                    _ => true,
                }
        };
        wait_for(
            kit,
            &format!("{preset} current {source:?} reply and frame"),
            ready,
        );
        // Current source readiness alone cannot cover commands from the underlying page.
        // Consume two consecutive FIFO boundaries after drawing all intervening real replies.
        let started = Instant::now();
        let mut quiet = 0;
        while quiet < 2 {
            assert!(
                started.elapsed() < PATIENCE,
                "{preset} startup commands kept changing"
            );
            if super::dialog_scroll::finish_commands(kit) {
                quiet += 1;
            } else {
                quiet = 0;
            }
        }
        let drawn = super::dialog_scroll::drawn_now(kit);
        assert!(ready(kit), "{preset} source changed before localization");
        assert_eq!(
            kit.state().screen,
            crate::presets::named(preset).unwrap().screen,
            "{preset} startup screen"
        );
        assert_eq!(
            drawn.as_ref().map(|d| d.name.as_str()),
            dialog,
            "{preset} startup dialog"
        );
        assert!(
            !painted_texts(kit).is_empty(),
            "{preset} startup frame is empty"
        );
    }
    if matches!(lang, "ru" | "uk") && std::env::var_os("EVOLITE_RU_SWEEP_INVENTORY").is_some() {
        eprintln!(
            "{lang}-source {preset} {source:?} {:?}",
            kit.ctx.content_rect().size()
        );
    }
    frames.check(kit, preset);
}

/// Addressable slice of the RU localization sweep for the 300-input dialog.
#[test]
#[ignore = "covered by the ordinary RU localization sweep"]
fn coins_many_russian_startup_labels() {
    let (_turn, mut kit) = demo_app("coins-many", "ru");
    let mut frames = LocalizedFrames::new();
    check_localized_startup(&mut kit, "coins-many", "ru", &mut frames);
    let failures = frames.failures("ru @1024x768");
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

fn check_localized_frame_texts(lang: &str) {
    let mut frames = LocalizedFrames::new();
    for preset in NAMES {
        if matches!(*preset, "sync" | "sync-nodes") {
            continue;
        }
        let (_turn, mut kit) = demo_app(preset, lang);
        check_localized_startup(&mut kit, preset, lang, &mut frames);
    }
    let failures = frames.failures(lang);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

const REUSABLE_RU_PRESETS: &[crate::presets::Open] = {
    use crate::presets::Open::*;
    &[
        NoIdentityContacts,
        NoIdentityTokens,
        NoIdentityCollection,
        NoIdentityWorkshop,
        NoIdentityApps,
        NoIdentityIdentity,
        Overview,
        OverviewAdvanced,
        Hidden,
        Units,
        Remind,
        Activity,
        ActivityCard,
        ActivityFilters,
        ActivityFiltersEmpty,
        ActivityLongNote,
        ActivityCardSelf,
        ActivityCardReceived,
        ActivityCardName,
        ActivityCardWithdrawalWaiting,
        ActivityCardWithdrawalPaid,
        ActivityCardPayout,
        ActivityCardLockNotAdded,
        ActivityCardShield,
        ActivityCardOld,
        ActivityCardPoolSent,
        ActivityCardPoolReceived,
        ActivityCardTopUp,
        ActivityCardLockUsed,
        ActivityCardLockPartly,
        ActivityCardLockNotReceived,
        ActivityCardLockUnknown,
        ActivityCardLongTitle,
        ActivityFeeUnknown,
        ActivityNotes,
        ActivitySearchNote,
        ActivityCardNote,
        ActivityCardAddNote,
        ActivityCardNoteEdit,
        ActivityCardNoteError,
        ActivityCardTaxTransfer,
        ActivityCardTaxReceived,
        ActivityCardTaxExplainer,
        ActivityCardTaxError,
        HistorySetAside,
        TopUpsSetAside,
        SendNote,
        SendNoteLimit,
        Send,
        SendContact,
        SendBook,
        OverviewMixed,
        ActivityMixed,
        SendCoinsMany,
        OverviewCoinsMany,
        ActivityMixing,
        ActivityMixingAdvanced,
        ActivityMixingDay,
        ActivityMixingCard,
        OverviewMixing,
        SendUnsignable,
        SendUnsignableShort,
        Receive,
        ReceiveFiat,
        ReceiveEarlierAll,
        ReceiveEarlierSearch,
        ReceiveEarlierNone,
        ActivityFiat,
        ActivityCardFiat,
        ActivityCardFiatOld,
        ActivityApps,
        ActivityTokens,
        Identity,
        Contacts,
        ContactProfile,
        MyQr,
        ContactsNoEncryption,
        IdentityKeys,
        IdentityKeysNoEncryption,
        IdentityKeysForeign,
        IdentityKeysNoDecryption,
        ContactsNoDecryption,
        IdentityNoSignIn,
        Apps,
        AppsDisconnected,
        Collection,
        CollectionPin,
        IdentitiesLong,
        CollectionIdentitiesLong,
        WorkshopIdentitiesLong,
        Workshop,
        WorkshopNew,
        WorkshopCollection,
        WorkshopModel,
        WorkshopModelCopy,
        WorkshopModelPage,
        WorkshopSaleDone,
        Probe,
        Settings,
        Appearance,
        AppearanceRate,
        Security,
        Backup,
        Notifications,
        Advanced,
        AdvancedWorkshop,
        OwnNode,
        Nodes,
        NodesDapi,
        About,
        Report,
        ReportLetter,
        Language,
        Wallets,
        WalletRename,
        NetworkSwitch,
    ]
};

/// Reuse stable startup views. Links, timers, staged operations, deferred dialogs and unknown
/// presets compare geometry from the original fresh startup. The labels always use a fresh app.
fn share_ru_startup(preset: &str) -> bool {
    let Some(p) = crate::presets::named(preset) else {
        return false;
    };
    if !matches!(p.startup, crate::presets::Startup::Screen)
        || p.data.is_some_and(|s| s.stall.is_some())
    {
        return false;
    }
    REUSABLE_RU_PRESETS.contains(&p.open)
}

/// The localized checks may share a steady startup frame. Forms whose answer arrived
/// during localization keep the original fresh 300 ms word-wrap observation. All unreviewed
/// scenarios, including Connect and the deliberately transient presets, also use that path.
fn wrap_source_present(kit: &Kit, preset: &str) -> bool {
    let app = kit.state();
    let preview = !app.send.recipient.is_empty()
        && app.send.previewed == app.send.recipient
        && app.send.preview.is_some();
    match localization_startup(preset).0 {
        LocalizationStartup::Snapshot => app.snapshot.as_ref().is_some_and(|s| s.wallet.is_some()),
        LocalizationStartup::SendCoins => {
            // UK keeps its original localization check even when a refusal or a partial
            // list is on screen; in that case wrapping gets its original independent startup.
            let expected = if matches!(preset, "coins-many" | "send-coins-many") {
                evolite_core::demo_coins::MANY_COINS
            } else {
                12
            };
            preview
                && app.send.coins.ask > 0
                && app
                    .send
                    .coins
                    .coins
                    .as_ref()
                    .is_some_and(|r| r.as_ref().is_ok_and(|c| c.len() == expected))
                && send_coins_frame(kit, preset, app.send.coins.ask)
        }
        LocalizationStartup::AddressPreview => preview,
        LocalizationStartup::ReceiveCoins => {
            app.receive.current_coins_answered() && app.receive.coins.is_some()
        }
        LocalizationStartup::Timed => false,
    }
}

fn startup_frames(lang: &str, half: Option<usize>, check_geometry: bool) {
    use super::smallest_window::{check_smallest_frame, check_wrap_1024, fresh_wrap_1024, shown};
    let mut localized = LocalizedFrames::new();
    let mut geometry = Vec::new();
    let mut wrapping = Vec::new();
    let inventory = std::env::var_os("EVOLITE_RU_SWEEP_INVENTORY").is_some();
    for (index, &preset) in NAMES
        .iter()
        .filter(|&&p| !matches!(p, "sync" | "sync-nodes"))
        .enumerate()
    {
        if half.is_some_and(|half| index % 2 != half) {
            continue;
        }
        let (shared_wrap, shared_geometry) = {
            let (_turn, mut kit) = demo_app(preset, lang);
            let reuse = check_geometry && share_ru_startup(preset);
            let wrap = wrap_source_present(&kit, preset);
            let before = (reuse || wrap).then(|| kit.state().snapshot.clone());
            let dialog = crate::components::dialog_seen(&kit.ctx).map(|d| d.id);
            let layout = shown(&kit);
            let screen = kit.state().screen;
            check_localized_startup(&mut kit, preset, lang, &mut localized);
            let unchanged = before.as_ref().is_some_and(|s| *s == kit.state().snapshot)
                && screen == kit.state().screen
                && dialog == crate::components::dialog_seen(&kit.ctx).map(|d| d.id);
            let shared_wrap =
                wrap && unchanged && layout == shown(&kit) && wrap_source_present(&kit, preset);
            if shared_wrap {
                check_wrap_1024(&kit, preset, &mut wrapping);
            }
            if inventory {
                eprintln!(
                    "{lang}-frame {preset} labels {:?} fresh",
                    kit.ctx.content_rect().size()
                );
            }
            if unchanged && reuse {
                check_smallest_frame(&mut kit, preset, lang, &mut geometry);
                if inventory {
                    eprintln!(
                        "{lang}-frame {preset} geometry {:?} shared",
                        kit.ctx.content_rect().size()
                    );
                }
            }
            (shared_wrap, unchanged && reuse)
        };
        if !shared_wrap {
            fresh_wrap_1024(preset, lang, &mut wrapping);
        }
        if inventory {
            eprintln!(
                "{lang}-frame {preset} wrap 1024x768 {}",
                if shared_wrap { "shared" } else { "fresh" }
            );
        }
        if check_geometry && !shared_geometry {
            let (_turn, mut kit) = demo_app(preset, lang);
            check_smallest_frame(&mut kit, preset, lang, &mut geometry);
            if inventory {
                eprintln!(
                    "{lang}-frame {preset} geometry {:?} fresh",
                    kit.ctx.content_rect().size()
                );
            }
        }
    }
    let mut failures = localized.failures(&format!("{lang} @1024x768"));
    failures.extend(
        wrapping
            .into_iter()
            .map(|w| format!("{lang} @1024x768 wrapping: {w}")),
    );
    failures.extend(
        geometry
            .into_iter()
            .map(|w| format!("{lang} @800x440: {w}")),
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

// The two halves of each language can run in separate nextest workers.
#[test]
fn russian_startup_frames_even() {
    startup_frames("ru", Some(0), true);
}
#[test]
fn russian_startup_frames_odd() {
    startup_frames("ru", Some(1), true);
}
#[test]
fn ukrainian_startup_frames_even() {
    startup_frames("uk", Some(0), false);
}
#[test]
fn ukrainian_startup_frames_odd() {
    startup_frames("uk", Some(1), false);
}

#[test]
#[ignore = "standalone RU localization and wrapping at 1024"]
fn russian_labels_and_wrapping_at_1024() {
    startup_frames("ru", None, false);
}

#[test]
#[ignore = "standalone RU localization"]
fn spoken_labels_and_painted_identity_are_localized_in_ru() {
    check_localized_frame_texts("ru");
}

#[test]
#[ignore = "standalone UK localization"]
fn spoken_labels_and_painted_identity_are_localized_in_uk() {
    check_localized_frame_texts("uk");
}

/// A Latin «identity» or «identities» standing as a word ('s glossary: never in ru or uk).
/// A DPNS name is the person's own («@werner555-identity-number-1…», 's long names): its
/// words are not the interface's.
fn latin_identity(text: &str) -> bool {
    text.split_whitespace()
        .filter(|token| !token.contains('@'))
        .any(latin_identity_in)
}

fn latin_identity_in(text: &str) -> bool {
    let l = text.to_lowercase();
    ["identity", "identities"].iter().any(|w| {
        l.match_indices(w).any(|(i, m)| {
            !l[..i]
                .chars()
                .next_back()
                .is_some_and(char::is_alphanumeric)
                && !l[i + m.len()..]
                    .chars()
                    .next()
                    .is_some_and(char::is_alphanumeric)
        })
    })
}

/// QA's case itself: «Add a name» for an identity without a name, in ru — its sentences
/// say «личность», never «identity».
#[test]
fn add_a_name_for_a_nameless_identity_says_it_in_ru() {
    let (_turn, mut kit) = demo_app("add-name", "ru");
    settled_preset(&mut kit, "add-name", egui::vec2(1024., 768.));
    show_wallet_edited(
        &mut kit,
        4,
        "an identity without a name",
        |w| {
            if let Some(id) = w.identity.as_mut() {
                id.names.clear();
            }
        },
        |_| true,
    );
    let latin: Vec<String> = painted_texts(&kit)
        .into_iter()
        .chain(
            kit.query_all_by(|n| n.label().is_some())
                .map(|n| n.accesskit_node().label().unwrap_or_default()),
        )
        .filter(|t| latin_identity(t))
        .collect();
    assert!(latin.is_empty(), "{latin:?}");
    assert!(
        has_words(&kit, "для вашей личности") || has_words(&kit, "Личность · кредиты"),
        "the nameless identity's own sentences"
    );
}

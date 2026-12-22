//! Tests of the real core, by area; the helpers they share are here.

use super::*;
use crate::network::{hrp_of, platform_address_on};

mod backup_tests;
mod balance_tests;
mod budget_tests;
mod coinjoin_tests;
mod dashpay_tests;
mod default_guard;
#[cfg(unix)]
mod folder_tests;
mod identity_tests;
mod not_seen_tests;
mod notes_tests;
mod offline_jobs;
mod passphrase_tests;
mod payment_tests;
mod snapshot_tests;
mod start_tests;
mod token_tests;
#[path = "../../../../../tests/reliability/ui_races/real.rs"]
pub(crate) mod ui_races;
mod wallet_tests;

const PHRASE: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

/// The text of every file under `dir`, as anyone with the disk could read it.
fn every_file_text(dir: &std::path::Path) -> String {
    let mut text = String::new();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            text += &every_file_text(&path);
        } else if let Ok(bytes) = std::fs::read(&path) {
            text += &String::from_utf8_lossy(&bytes);
        }
    }
    text
}

fn has_notes(core: &Real) -> bool {
    core.notes.lock().unwrap().is_some()
}

/// The wallet folder the tests use.
const TEST_WALLET: &str = "0000beef";

/// A core over a vault sealed with `password` in a fresh temp dir; nothing is started.
pub(super) fn core_with_vault(name: &str, password: &str) -> Real {
    let dir = std::env::temp_dir().join(format!("evolite-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let paths = Paths::new(dir.clone(), TEST_WALLET);
    let meta = VaultMeta {
        network: network().into(),
        wallet_id: "ab".repeat(32),
        birth_height: 1_000,
        word_count: 12,
        created_at: 1_793_000_000,
    };
    let cheap = KdfParams {
        memory_kib: 256,
        iterations: 1,
        parallelism: 1,
    };
    let file = vault::seal(&vault::Secret::new(PHRASE, ""), password, meta, cheap).unwrap();
    vault::save(&paths.vault, &file).unwrap();
    let (out, _) = std::sync::mpsc::channel();
    Real::new(dir, TEST_WALLET.into(), out, Arc::new(|| {}))
}

/// Unlock starts identity discovery behind the Platform readiness gate. Stop it
/// before setting a synthetic ready status on a store-only chain.
pub(super) fn stop_offline_discovery(core: &Real) {
    core.discovery_run.fetch_add(1, Ordering::Relaxed);
    let _ = core.keyed_tasks.cut();
}

fn pw(text: &str) -> Password {
    Password::new(text.into())
}

/// Seals PHRASE (with its real `WalletId`) as wallet `id` of the data folder `dir`.
fn seal_wallet(dir: &std::path::Path, id: &str) {
    let meta = VaultMeta {
        network: network().into(),
        wallet_id: hex(
            &chain::wallet_id_of(&evolite_chain::seed_from(PHRASE, "").unwrap()).unwrap(),
        ),
        birth_height: 1_000,
        word_count: 12,
        created_at: 1_793_000_000,
    };
    let cheap = KdfParams {
        memory_kib: 256,
        iterations: 1,
        parallelism: 1,
    };
    let file = vault::seal(&vault::Secret::new(PHRASE, ""), "pw", meta, cheap).unwrap();
    vault::save(&wallets::wallet_dir(dir, id).join("wallet.json"), &file).unwrap();
}

fn core_at(dir: &std::path::Path, id: &str) -> Real {
    let (out, _) = std::sync::mpsc::channel();
    Real::new(dir.to_owned(), id.into(), out, Arc::new(|| {}))
}

fn fresh_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("evolite-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

/// A start whose store was opened ahead, after an adding start that ends when `release`
/// is sent; the store is open when this returns.
async fn opened_ahead(dir: &std::path::Path) -> (Real, Real, tokio::sync::oneshot::Sender<()>) {
    seal_wallet(dir, "bbbb0002");
    let adding = core_at(dir, "cccc0003");
    adding.chain.retire();
    let (release, held) = tokio::sync::oneshot::channel::<()>();
    let adding_start = tokio::spawn(async move {
        let _ = held.await;
        false
    });
    let (said, before) = watch::channel(false);
    let _ = said.send(true);
    let mut back = core_at(dir, "bbbb0002");
    back.start_chain(
        Some(adding.chain.clone()),
        Some(adding_start),
        Some(before),
        true,
    );
    let opened = async {
        while !back.chain.store_open() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    assert!(tokio::time::timeout(PATIENCE, opened).await.is_ok());
    (adding, back, release)
}

/// The core of wallet "bbbb0002" with its store open, as after its unlock (no SPV client
/// in a test), and the onboarding that "Add a wallet" makes from it: its chain parked.
async fn adding_from_open_store(dir: &std::path::Path) -> (Arc<Chain>, Real) {
    seal_wallet(dir, "bbbb0002");
    let mut from = core_at(dir, "bbbb0002");
    from.chain
        .open_store_only(&from.paths.chain)
        .await
        .expect("the store opens");
    from.rescanned_from = Some(1_234);
    // A rescan asked before "Add a wallet" and not finished yet.
    OwedRescan::add(
        &mut from.rescan_owed,
        [0xa; 32],
        1_600_000,
        vec!["t".into()],
        Vec::new(),
    );
    let chain = from.chain.clone();
    let mut adding = core_at(dir, "cccc0003");
    hand_on_chain(&mut from, &mut adding, true);
    (chain, adding)
}

fn count(n: &std::sync::atomic::AtomicUsize) -> usize {
    n.load(Ordering::Relaxed)
}

/// The masternode lists in, as dash-spv reports them once they are.
fn lists_in(chain: &Chain) {
    chain.set_status(|s| {
        s.masternodes = Some(sync::Stage {
            height: 1_000,
            target: 1_000,
            done: true,
        })
    });
}

/// How long a test waits for what must happen: generous, so a loaded machine (a full check
/// beside another build) only makes it slower, never red. A test that passes waits
/// only as long as the thing takes.
const PATIENCE: Duration = Duration::from_secs(60);

/// Waits until `done` holds, up to [`PATIENCE`]; fails the test with `what` otherwise.
async fn until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + PATIENCE;
    while !done() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "{what}: not within {PATIENCE:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Waits up to [`PATIENCE`] for `n` to reach `want` (a spawned ask).
async fn counted(n: &std::sync::atomic::AtomicUsize, want: usize) -> usize {
    let deadline = tokio::time::Instant::now() + PATIENCE;
    while count(n) < want && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    count(n)
}

fn some_identity() -> String {
    Identifier::from([7; 32]).to_string(Encoding::Base58)
}

/// A chain's start under way, ending when the sender is used (or dropped).
fn held_start() -> (
    tokio::sync::oneshot::Sender<()>,
    tokio::task::JoinHandle<bool>,
) {
    let (release, held) = tokio::sync::oneshot::channel::<()>();
    let start = tokio::spawn(async move {
        let _ = held.await;
        true
    });
    (release, start)
}

fn entry(core: &mut Real, id: &str) -> WalletEntry {
    core.wallet_entries()
        .into_iter()
        .find(|w| w.id == id)
        .expect("the wallet is listed")
}

fn answer_of(event: Option<Event>) -> (DoneWhat, Result<(), CoreError>) {
    match event {
        Some(Event::Done { what, result, .. }) => (what, result),
        other => panic!("{other:?}"),
    }
}

/// The core of `core_with_vault` with its wallet open (no keys: nothing can be signed).
fn opened(name: &str, password: &str) -> Real {
    let mut core = core_with_vault(name, password);
    let meta = core.saved.clone().unwrap();
    core.unlocked = Some(Unlocked {
        id: [0; 32],
        meta,
        keys: None,
        seed: None,
        passphrase: false,
    });
    core
}

/// An open test vault and local lists for the series commands' readiness check.
/// Neither the chain nor a wallet client is started.
pub(super) fn series_core(dir: &std::path::Path) -> Real {
    seal_wallet(dir, TEST_WALLET);
    let mut core = core_at(dir, TEST_WALLET);
    core.unlocked = Some(Unlocked {
        id: [0; 32],
        meta: core.saved.clone().unwrap(),
        keys: Some(keys_of(PHRASE).unwrap()),
        seed: None,
        passphrase: false,
    });
    lists_in(&core.chain);
    core
}

/// Events compared by what they say (`Event` has no `PartialEq`).
fn debug(event: &Option<Event>) -> String {
    format!("{event:?}")
}

/// Spends reaching the password gate. A proposal needs a live review ticket
/// first and has its own gate tests in budget_tests.
pub(super) fn every_spend() -> Vec<Spend> {
    use evolite_api::series::{NewModel, SeriesKind, SeriesTarget};
    let recipient = |to: &str| SendTo {
        to: to.into(),
        amount: 10_000,
        all: false,
    };
    vec![
        Spend::Send {
            coins: None,
            fee_rate: None,
            fee_shown: None,
            id: 0,
            from: Source::Core,
            to: "yMrDQWqicXKL8xdJg23oYVVqKNtm5AwvXQ".into(),
            amount: 10_000,
            note: None,
            rate: None,
        },
        Spend::TopUpIdentity { amount: 10_000 },
        Spend::ResumeTopUp,
        Spend::FundAddress { amount: 10_000 },
        Spend::ResumeFundAddress {
            lock: format!("{}:0", "ab".repeat(32)),
            address: "address".into(),
            locked: 100_000,
        },
        Spend::CreateIdentity {
            name: Some("satoshi-test".into()),
            top_up: 10_000,
        },
        Spend::CreateIdentity {
            name: None,
            top_up: 10_000,
        },
        Spend::ResumeIdentity,
        Spend::AddName {
            name: "satoshi-test".into(),
            contest_fund: None,
            link: None,
        },
        // FEAT-0069 stage 3: a question to the masternodes, its fund understood.
        Spend::ProposalVote {
            proposal_id: "poll".into(),
            choice: evolite_api::proposals::Answer::Yes,
            nodes: vec!["node".into()],
            last_ok: false,
        },
        Spend::CreateProposal {
            resume: None,
            question: evolite_api::proposals::Question {
                title: "Raise the evonode count?".into(),
                description: "More load for the beta.".into(),
                url: None,
                pass_percent: 60,
                min_turnout_percent: 20,
                ends_in_days: 14,
            },
            fund_understood: true,
        },
        // A name given up, closed for good with its second confirmation.
        Spend::GiveUpName {
            label: "satoshi-test".into(),
            document_id: "F5teLR3Vq4JjzQA7jgdGjZQvJbKpMubbu5dsC4MJd1Eh".into(),
            close: true,
            close_confirmed: true,
        },
        Spend::Shield {
            from: ShieldSource::Core,
            amount: 10_000,
        },
        Spend::Unshield { amount: 10_000 },
        Spend::SendMixed {
            id: 0,
            to: "yMrDQWqicXKL8xdJg23oYVVqKNtm5AwvXQ".into(),
            amount: 10_000,
            note: None,
            rate: None,
            accept_excess: 0,
        },
        // «Mixed» as an ordinary payment, which the core refuses (it goes as
        // `SendMixed`) — but only past the password.
        Spend::Send {
            coins: None,
            fee_rate: None,
            fee_shown: None,
            id: 0,
            from: Source::Mixed,
            to: "yMrDQWqicXKL8xdJg23oYVVqKNtm5AwvXQ".into(),
            amount: 10_000,
            note: None,
            rate: None,
        },
        Spend::TopUpFromPool { amount: 10_000 },
        Spend::AddContact {
            name: "alice".into(),
            terms: evolite_api::ContactTerms::new(
                "owner",
                "alice",
                evolite_api::ContactsChannel::Public,
                None,
            ),
        },
        Spend::AcceptContact {
            terms: evolite_api::ContactTerms::new(
                "owner",
                "F5teLR3Vq4JjzQA7jgdGjZQvJbKpMubbu5dsC4MJd1Eh",
                evolite_api::ContactsChannel::Public,
                Some(false),
            ),
        },
        Spend::SaveProfile {
            display: "A".into(),
            about: String::new(),
            avatar_url: None,
        },
        Spend::ApproveApp { id: 7, grant: None },
        Spend::GiftNft {
            id: "nft".into(),
            to: "@alice".into(),
        },
        // An IdentityUpdate the identity pays for, so behind the password.
        Spend::DisconnectApp { id: "app".into() },
        Spend::WithdrawRewards {
            review: None,
            pro_tx: "node".into(),
            to: "recipient".into(),
            amount: 10_000,
        },
        // From the pool, and a refused one's money back into it.
        Spend::CreateIdentityFromPool {
            name: None,
            exit: 3_000_000,
        },
        Spend::ShieldRefund,
        // The mixed-coin asset lock.
        Spend::CreateIdentityFromMixed {
            name: None,
            amount: 3_000_000,
            accept_excess: 0,
        },
        Spend::TopUpFromMixed {
            amount: 1_000_000,
            accept_excess: 0,
        },
        Spend::ShieldFromMixed {
            amount: 1_000_000,
            accept_excess: 0,
        },
        Spend::SendMany {
            id: 72,
            recipients: vec![recipient("one"), recipient("two")],
            note: None,
            rate: None,
            coins: None,
            fee_rate: None,
            fee_shown: None,
        },
        Spend::SetNameLink {
            label: "alice".into(),
            url: None,
        },
        Spend::UnshieldToCore { amount: 10_000 },
        Spend::SendToken {
            token_id: "missing".into(),
            to: "alice".into(),
            amount: 1,
        },
        Spend::ClaimToken {
            token_id: "missing".into(),
            scheduled: true,
        },
        Spend::BuyToken {
            token_id: "missing".into(),
            count: 1,
            agreed: 5,
        },
        Spend::IssuerAction {
            token_id: "missing".into(),
            op: evolite_api::tokens::IssuerOp::Burn { amount: 1 },
        },
        Spend::UpdateKeys {
            identity: "owner".into(),
            add: vec![evolite_api::key_plan::KeyRequest::Tokens],
            disable: vec![],
        },
        Spend::RegisterContract {
            identity: "owner".into(),
            draft: evolite_api::contracts::ContractDraft::NftCollection {
                description: None,
                keywords: vec![],
                main_contract: None,
            },
            fee_max: 1,
        },
        Spend::NftBatch {
            target: SeriesTarget {
                identity: "owner".into(),
                contract: "c".into(),
                model: "m".into(),
            },
            kind: SeriesKind::Mint { count: 1 },
            fee_max: 1,
        },
        Spend::ContinueSeries { id: 1, fee_max: 1 },
        Spend::CreateModel {
            identity: "owner".into(),
            contract: "c".into(),
            model: NewModel {
                name: "example".into(),
                description: String::new(),
                supply: 1,
                image: vec![],
            },
            mint: 1,
            fee_max: 1,
        },
        Spend::ResendRequests {
            identity: "owner".into(),
            contact: None,
        },
    ]
}

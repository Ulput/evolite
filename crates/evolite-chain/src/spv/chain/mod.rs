//! The chain side of the core on platform-wallet: one `PlatformWalletManager` with its SPV client
//! (dash-spv) and a SQLite store (platform-wallet-storage). The manager holds the wallet watch-only
//! — no private keys: the core signs with keys it derives from the phrase while the wallet is
//! open. History, coins and the scan height are on disk, so opening the wallet again picks up
//! where it was instead of rescanning.
//!
//! Proofs of Platform data are checked against quorum keys from this SPV client's own verified
//! masternode list ([`SpvContextProvider`]), not a server's.

pub mod address_fund;
pub mod addresses;
mod contacts;
mod contests;
mod contract_write;
mod contracts;
#[cfg(feature = "credit-demo")]
mod credit_demo;
mod funding_keys;
pub(crate) mod governance;
mod governance_fee;
mod held_spends;
#[cfg(test)]
mod legacy_tests;

#[cfg(test)]
pub(crate) async fn offline_wallet(name: &str) -> (Chain, Arc<PlatformWallet>, ChainPaths) {
    let paths = addresses::tests::store_paths(name, true);
    let (chain, wallet, _) = addresses::tests::open_on(&paths).await;
    chain.set_status(|s| {
        s.masternodes = Some(crate::sync::Stage {
            height: 100,
            target: 100,
            done: true,
        })
    });
    (chain, wallet, paths)
}

#[cfg(test)]
mod manual_inputs;
pub mod shared_reserve;
pub use held_spends::unconfirmed_txids;
mod identities;
mod masternodes;

#[cfg(test)]
#[path = "../../../../../tests/reliability/updates/list.rs"]
pub(crate) mod updates_list;

pub mod mixed_lock;
mod name_give_up;
mod nft_series;
mod proposals;
pub use proposals::ProposalError;
pub mod rebroadcast;
mod registration;
pub(crate) use registration::PendingAddressWrite;
mod registration_claims;
mod shared_flow;
pub mod sign_message;
#[cfg(feature = "test-support")]
mod snapshot_fixture;
mod store_read;
#[cfg(feature = "test-support")]
pub use snapshot_fixture::SnapshotFixture;
mod token_actions;
mod token_manage;
mod tokens;

pub use contacts::*;
pub use contracts::WriteToken;
pub use identities::*;
pub use masternodes::{
    MasternodesRead, Mine, PHRASE_VOTING_KEYS, RewardWithdrawalError, RewardWithdrawalOutcome,
    ShareRewards, fork_v24, held_collateral, list_has_v3, lists_in, our_voting_keys,
    same_masternode_history, wallet_masternodes,
};
pub use name_give_up::{
    GiveUpChoices, GiveUpError, GiveUpTarget, NameNow, give_up_failure, name_now_of,
};
pub use store_read::*;
pub use token_actions::{Bought, BuyRefused, ClaimDoc, Claimable, Every, Offer, Perpetual};
pub use token_manage::{IssuerDoc, IssuerDocKind, IssuerDone, IssuerOp};
pub use tokens::{CrawlFailure, CrawlTokens, Facts as TokenFacts, Found as FoundTokens};

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use dash_sdk::SdkBuilder;
use dash_sdk::platform::transition::put_settings::PutSettings;
use dash_spv::ClientConfig;
use dpp::address_funds::PlatformAddress;
use dpp::identity::IdentityPublicKey;
use dpp::identity::accessors::IdentityGettersV0;
use dpp::identity::identity_public_key::accessors::v0::IdentityPublicKeyGettersV0;
use dpp::platform_value::string_encoding::Encoding;
use dpp::prelude::Identifier;
use key_wallet::account::account_collection::{DashpayAccountKey, PlatformPaymentAccountKey};
use key_wallet::bip32::DerivationPath;
use key_wallet::dashcore::Address;
use key_wallet::wallet::initialization::WalletAccountCreationOptions;
use key_wallet::wallet::managed_wallet_info::transaction_builder::TransactionBuilder;
use key_wallet_manager::WalletId;
use platform_wallet::events::PlatformEventHandler;
use platform_wallet::wallet::identity::network::IdentityDiscoveryOptions;
use platform_wallet::{
    AssetLockFunding, AssetLockFundingType, AssetLockStatus, AutoAcceptProofSource, ProfileUpdate,
};
use platform_wallet::{PlatformWallet, PlatformWalletManager, SEND_FUNDING_SOURCES};
use platform_wallet_storage::sqlite::{SqlitePersister, SqlitePersisterConfig};

use crate::provider::{NotYet, SpvContextProvider};
use crate::sync::{Phase, Reporter, SyncStatus, VerifiedLocks};
use crate::{dashpay, identity};

/// Headless tests: the checked-list answer `registration_listed` returns instead of SPV.
#[cfg(any(test, feature = "test-support"))]
type RegistrationListedForTest =
    Mutex<Option<Option<(evolite_api::MasternodeKind, Option<String>)>>>;

/// The SQLite store with the DashPay backfill record and the spent-coin claims it does not keep
/// ([`crate::store`]).
type Manager = PlatformWalletManager<crate::store::Store<SqlitePersister>>;

/// Where the chain side keeps its files.
#[derive(Clone)]
pub struct ChainPaths {
    /// dash-spv's headers, filters and masternode lists.
    pub spv: PathBuf,
    /// platform-wallet's state: public data only, never keys.
    pub store: PathBuf,
    /// "Own node": Core's only peer, read at the start ([`crate::node`]).
    pub core_node: PathBuf,
    /// When each unconfirmed spend the wallet holds was first seen, txid → seconds
    /// since 1970, so the mempool's 24 h count from then across restarts ([`held_spends`]).
    pub held_since: PathBuf,
}

#[derive(Clone)]
enum Client {
    Spv(Arc<platform_wallet::SpvRuntime>),
    #[cfg(any(test, feature = "test-support", feature = "credit-demo"))]
    Offline(Arc<AtomicBool>),
}

impl Client {
    fn running(&self) -> bool {
        match self {
            Self::Spv(runtime) => runtime.is_running(),
            #[cfg(any(test, feature = "test-support", feature = "credit-demo"))]
            Self::Offline(running) => running.load(Ordering::Relaxed),
        }
    }

    async fn stop(&self) -> Result<(), String> {
        match self {
            Self::Spv(runtime) => runtime.stop().await.map_err(|e| e.to_string()),
            #[cfg(any(test, feature = "test-support", feature = "credit-demo"))]
            Self::Offline(_) => Ok(()),
        }
    }
}

pub struct Chain {
    reward_payout_cache: tokio::sync::Mutex<masternodes::PayoutCache>,
    #[cfg(feature = "credit-demo")]
    demo: Option<credit_demo::Demo>,
    manager: tokio::sync::Mutex<Option<Arc<Manager>>>,
    /// Held while [`Chain::start`] builds the manager, and by [`Chain::stop`]: one start at a
    /// time, and a stop waits for a start under way. [`Chain::manager`] waits for neither
    /// (: every command stood in line for the whole start).
    starting: tokio::sync::Mutex<()>,
    /// The last spawned client, queryable without waiting for the manager lock.
    client: Mutex<Option<Client>>,
    /// The store is open and its wallets are loaded: a manager is in `manager`, maybe before
    /// its SPV client starts (: that took 12 s in a release build and half a minute or
    /// more in a debug one, and the wallet's identities, balance and history waited for it).
    store_open: AtomicBool,
    /// The pool as last read, with its wallet: shown while a read has to wait.
    #[cfg(feature = "pool")]
    pub(crate) last_pool: Mutex<Option<(WalletId, crate::platform::pool::PoolView)>>,
    /// P. 2: each connected wallet's key of its note tags
    /// (`evolite_local::pool_history::tag_key`), from the seed at the connection; in memory only.
    #[cfg(feature = "pool")]
    pub(crate) pool_tag_keys: Mutex<HashMap<WalletId, zeroize::Zeroizing<[u8; 32]>>>,
    /// (R3): told after a pool pass that failed on something passing; the pool's
    /// task makes one early pass (`connect_pool`).
    pub(crate) pool_retry: Arc<tokio::sync::Notify>,
    /// Its core has been replaced: a start not yet made is not made.
    retired: AtomicBool,
    status: Arc<Mutex<SyncStatus>>,
    /// What Platform said of top-up locks that the store cannot keep: "already taken" while
    /// the lock has no ChainLock proof yet (platform-wallet then leaves its status as it was).
    /// Until the app closes.
    top_up_notes: Mutex<HashMap<key_wallet::dashcore::OutPoint, TopUpNote>>,
    /// Transactions whose InstantLock was verified (R-1): the rest are not shown as InstantSend.
    instant_locks: VerifiedLocks,
    /// The wallets whose asset-lock funding keys could not be checked against the
    /// store: no new asset lock for them until a read succeeds.
    funding_keys_unchecked: std::sync::Mutex<std::collections::BTreeSet<WalletId>>,
    /// [`ChainPaths::held_since`] of the store open.
    held_since: Mutex<Option<PathBuf>>,
    /// The wallet's records as the store keeps them, read by the core after each new
    /// record (`set_stored_history`): rounds are counted over them and the ones in memory.
    stored_history: std::sync::Mutex<
        Arc<Vec<key_wallet::managed_account::transaction_record::TransactionRecord>>,
    >,
    /// The store the manager writes through, kept to write the address pools platform-wallet
    /// leaves out ([`Self::save_pools`]).
    persister: Mutex<Option<Arc<crate::store::Store<SqlitePersister>>>>,
    /// SPV item 3: the coins this chain locked for platform-wallet's builders not to take (not
    /// final), with how many builds under way hold each: [`crate::convert::freeze_unfinal`].
    frozen: Arc<Mutex<Frozen>>,
    /// R-4: the collateral outpoints of the wallet's own masternodes, as the masternode
    /// list last showed them ([`Self::set_collateral_outpoints`]); none until it is read.
    collateral_outpoints:
        Arc<std::sync::RwLock<std::collections::BTreeSet<key_wallet::dashcore::OutPoint>>>,
    /// Verified ProRegTx claims for every SML entry, from history, the local cache or DAPI.
    registration_claims: Arc<registration_claims::RegistrationClaims>,
    /// Headless tests: the checked-list answer `registration_listed` returns instead of SPV.
    #[cfg(any(test, feature = "test-support"))]
    registration_listed_for_test: RegistrationListedForTest,
    /// Headless tests: the prepared collateral `registration_prepared_collateral` returns.
    #[cfg(any(test, feature = "test-support"))]
    registration_prepared_for_test: Mutex<Option<crate::registration::PreparedCollateral>>,
    /// The coins held for shared registrations not yet sent, with when
    /// ([`shared_reserve`]); read from its file when the store opens.
    shared_reserve: Mutex<Option<Arc<shared_reserve::Reserve>>>,
    /// Ordinary spends may overlap, but a proposal needs an exclusive input check
    /// until its signed inputs enter the durable reservation set.
    pub(crate) proposal_spend: tokio::sync::RwLock<()>,
    proposal_change: std::sync::RwLock<Vec<String>>,
    /// Signed proposal inputs must remain unavailable even before wallet relay.
    proposal_reserve:
        std::sync::RwLock<Option<std::collections::HashSet<key_wallet::dashcore::OutPoint>>>,
    /// A masternode list supplied by an offline test instead of the SPV client.
    #[cfg(test)]
    test_masternode_list:
        std::sync::Mutex<Option<Vec<platform_wallet::masternode::MasternodeListSummary>>>,
    /// One local load with a stale balance mirror, before publication.
    #[cfg(test)]
    pub(crate) mismatch_next_balance: AtomicBool,
    #[cfg(test)]
    forbid_payment: bool,
    /// The network's contracts kept on this computer (C5), opened with the store.
    contracts: Mutex<Option<Arc<crate::platform::contracts::ContractCache>>>,
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) workshop_fixture: Mutex<Option<Arc<crate::workshop_read::WorkshopFixture>>>,
    /// W7 «Given»: which model a Workshop copy is of — read once, kept (it never changes).
    pub(crate) instance_models: Mutex<std::collections::HashMap<Identifier, Identifier>>,
    /// The Workshop's model pictures read this run, to draw ([`Self::workshop_picture`]).
    workshop_pictures: Mutex<Vec<WorkshopPicture>>,
    /// Each collection's model documents, read once a run for the Collection.
    pub(crate) nft_models:
        crate::platform::workshop_read::model_cache::ModelCache<Arc<Vec<dpp::document::Document>>>,
    /// At most [`NFT_READS`] identities' NFT lists read at once.
    pub(crate) nft_reads: tokio::sync::Semaphore,
    /// The passes in a row each gift's contract was not read, for this run
    /// (`workshop_read::search::of_the_standard`).
    pub(crate) nft_not_read: Mutex<std::collections::HashMap<String, u8>>,
    /// Platform reads past [`Self::ready`]: the ones that would go to the network.
    #[cfg(any(test, feature = "test-support"))]
    pub proof_reads: std::sync::atomic::AtomicUsize,
    /// Starts asked ([`Self::mark_starting`]) and stops made: which path restarts the chain
    #[cfg(any(test, feature = "test-support"))]
    pub starts: std::sync::atomic::AtomicUsize,
    #[cfg(any(test, feature = "test-support"))]
    pub stops: std::sync::atomic::AtomicUsize,
    /// DashPay scans asked of this chain: an onboarding's import goes through the parked one
    #[cfg(any(test, feature = "test-support"))]
    pub dashpay_scans: std::sync::atomic::AtomicUsize,
}

/// (R1): how often the SDK asks another node before a read fails. Its own default is
/// 3; the pool's scan reads its notes in many long chunks, and on testnet one chunk spent all
/// three on nodes a block or two behind and failed the whole pass. A broadcast
/// tried again elsewhere is the same signed transition with the same nonce: no second write. The
/// waits stay capped by `sent::run` and `names::within`.
const PLATFORM_RETRIES: usize = 8;

/// (R1b): how many blocks a node's answer may be behind the highest height seen
/// before the SDK calls the node stale and asks another. The SDK's own is 1; on testnet nearly
/// every node is 2–3 behind and the pool's scan asked again and again until a chunk failed the
/// pass. With 6, QA's three first scans of a fresh copy all finished. The answer is
/// still proved against the quorum that signed it, only up to six blocks (under a minute)
/// older; a read right after a write of ours counts «not seen» as not known. Never
/// `with_time_tolerance(None)`: the signed time within 31 minutes is the absolute guard.
pub(crate) const PLATFORM_HEIGHT_TOLERANCE: u64 = 6;

/// The SDK for `network`, with this app's request rules.
fn sdk_builder(network: evolite_api::Network) -> SdkBuilder {
    let builder = match network {
        evolite_api::Network::Testnet => SdkBuilder::new_testnet(),
        evolite_api::Network::Mainnet => SdkBuilder::new_mainnet(),
    };
    builder
        .with_settings(dash_sdk::RequestSettings {
            retries: Some(PLATFORM_RETRIES),
            ..Default::default()
        })
        .with_height_tolerance(Some(PLATFORM_HEIGHT_TOLERANCE))
}

/// (A): each wallet's pool passes in this run, as [`SyncStatus`] keeps them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PoolCounts {
    pub passed: std::collections::BTreeMap<[u8; 32], u64>,
    pub failed: std::collections::BTreeMap<[u8; 32], (u32, &'static str)>,
    /// (R2): the passes failed on something passing, counted apart.
    pub waited: std::collections::BTreeMap<[u8; 32], (u32, &'static str)>,
}

/// How many identities' NFT lists are read at the same time.
pub const NFT_READS: usize = 3;

impl Default for Chain {
    fn default() -> Self {
        Self {
            #[cfg(feature = "credit-demo")]
            demo: None,
            reward_payout_cache: Default::default(),
            manager: tokio::sync::Mutex::new(None),
            starting: tokio::sync::Mutex::new(()),
            client: Mutex::new(None),
            store_open: AtomicBool::new(false),
            #[cfg(feature = "pool")]
            last_pool: Mutex::new(None),
            #[cfg(feature = "pool")]
            pool_tag_keys: Mutex::new(HashMap::new()),
            pool_retry: Arc::new(tokio::sync::Notify::new()),
            retired: AtomicBool::new(false),
            status: Arc::new(Mutex::new(SyncStatus {
                network: crate::network::name(),
                ..Default::default()
            })),
            top_up_notes: Mutex::new(HashMap::new()),
            instant_locks: VerifiedLocks::default(),
            funding_keys_unchecked: Default::default(),
            held_since: Default::default(),
            stored_history: Default::default(),
            persister: Mutex::new(None),
            frozen: Default::default(),
            collateral_outpoints: Default::default(),
            registration_claims: Arc::new(Default::default()),
            #[cfg(any(test, feature = "test-support"))]
            registration_listed_for_test: Mutex::new(None),
            #[cfg(any(test, feature = "test-support"))]
            registration_prepared_for_test: Mutex::new(None),
            shared_reserve: Default::default(),
            proposal_spend: Default::default(),
            proposal_change: Default::default(),
            proposal_reserve: std::sync::RwLock::new(Some(Default::default())),
            #[cfg(test)]
            test_masternode_list: Default::default(),
            #[cfg(test)]
            mismatch_next_balance: AtomicBool::new(false),
            #[cfg(test)]
            forbid_payment: false,
            contracts: Mutex::new(None),
            #[cfg(any(test, feature = "test-support"))]
            workshop_fixture: Mutex::new(None),
            instance_models: Mutex::new(std::collections::HashMap::new()),
            workshop_pictures: Mutex::new(Vec::new()),
            nft_models: Default::default(),
            nft_reads: tokio::sync::Semaphore::new(NFT_READS),
            nft_not_read: Mutex::new(std::collections::HashMap::new()),
            #[cfg(any(test, feature = "test-support"))]
            proof_reads: Default::default(),
            #[cfg(any(test, feature = "test-support"))]
            starts: Default::default(),
            #[cfg(any(test, feature = "test-support"))]
            stops: Default::default(),
            #[cfg(any(test, feature = "test-support"))]
            dashpay_scans: Default::default(),
        }
    }
}

/// Where credits go.
pub enum CreditPayee {
    /// Another identity (a resolved DPNS name): a credit transfer.
    Identity(Identifier),
    /// A Platform address (`tdash1…`): credits stay on Platform.
    Platform(PlatformAddress),
    /// A Core address: a withdrawal, paid out by masternodes some blocks later.
    Core(Address),
}

mod identity_transfer_status;

/// Whether a failed identity payment can safely release its reservation.
#[derive(Debug)]
pub struct CreditSendError {
    pub reason: String,
    refused: bool,
}

impl CreditSendError {
    pub(crate) fn before_submission(reason: String) -> Self {
        Self {
            reason,
            refused: true,
        }
    }

    /// The transition was written, so a repeat could pay a second time.
    #[cfg(feature = "credit-demo")]
    fn after_submission(reason: String) -> Self {
        Self {
            reason,
            refused: false,
        }
    }

    /// Classify only the SDK answer returned by this identity's own transfer.
    pub fn identity_transfer(payer: &Identifier, error: dash_sdk::Error) -> Self {
        if let Some(
            refusal @ platform_wallet::PlatformWalletError::InsufficientIdentityCredits {
                identity_id,
                ..
            },
        ) = platform_wallet::error::promote_identity_insufficient_balance(&error)
            && identity_id == *payer
        {
            return Self::from(refusal);
        }
        Self {
            reason: error.to_string(),
            refused: false,
        }
    }

    pub(crate) fn ambiguous(reason: String) -> Self {
        Self {
            reason,
            refused: false,
        }
    }

    pub fn refused(&self) -> bool {
        self.refused
    }
}

impl From<platform_wallet::PlatformWalletError> for CreditSendError {
    fn from(error: platform_wallet::PlatformWalletError) -> Self {
        // Only a typed consensus refusal establishes that the transfer did not execute.
        // Even WalletNotFound may arise while the SDK updates the wallet after the write.
        let refused = matches!(
            error,
            platform_wallet::PlatformWalletError::InsufficientIdentityCredits { .. }
        );
        Self {
            reason: error.to_string(),
            refused,
        }
    }
}

#[cfg(test)]
mod credit_send_error_tests {
    use super::*;
    use platform_wallet::PlatformWalletError;

    #[test]
    fn only_the_original_consensus_balance_refusal_of_this_payer_is_definitive() {
        use dpp::consensus::state::identity::IdentityInsufficientBalanceError;
        let payer = Identifier::new([1; 32]);
        let balance_error = |id| {
            let refusal = IdentityInsufficientBalanceError::new(id, 1, 2);
            dash_sdk::Error::Protocol(dpp::ProtocolError::ConsensusError(Box::new(refusal.into())))
        };
        assert!(CreditSendError::identity_transfer(&payer, balance_error(payer)).refused());
        for error in [
            balance_error(Identifier::new([2; 32])),
            dash_sdk::Error::StateTransitionResultUnconfirmed(Box::new(balance_error(payer))),
            dash_sdk::Error::Generic("identity has insufficient credits".into()),
        ] {
            assert!(!CreditSendError::identity_transfer(&payer, error).refused());
        }
    }

    #[test]
    fn only_a_known_refusal_allows_another_identity_payment() {
        assert!(CreditSendError::before_submission("signer unavailable".into()).refused());
        for error in [
            PlatformWalletError::InvalidIdentityData(newer_protocol_error_text(16, 15)),
            PlatformWalletError::InvalidIdentityData("Proof verification error".into()),
            PlatformWalletError::WalletNotFound("wallet".into()),
        ] {
            assert!(!CreditSendError::from(error).refused());
        }
    }
}

/// Build the pinned SDK's real consensus refusal for offline payment transport tests.
#[cfg(feature = "test-support")]
pub fn test_identity_credit_refusal(payer: Identifier, unconfirmed: bool) -> CreditSendError {
    test_identity_refusal_of(payer, payer, unconfirmed)
}

#[cfg(feature = "test-support")]
pub fn test_foreign_identity_credit_refusal(
    payer: Identifier,
    other: Identifier,
) -> CreditSendError {
    test_identity_refusal_of(payer, other, false)
}

#[cfg(feature = "test-support")]
fn test_identity_refusal_of(
    payer: Identifier,
    refused: Identifier,
    unconfirmed: bool,
) -> CreditSendError {
    use dpp::consensus::state::identity::IdentityInsufficientBalanceError;
    let cause = IdentityInsufficientBalanceError::new(refused, 0, 20_000);
    let error =
        dash_sdk::Error::Protocol(dpp::ProtocolError::ConsensusError(Box::new(cause.into())));
    let error = if unconfirmed {
        dash_sdk::Error::StateTransitionResultUnconfirmed(Box::new(error))
    } else {
        error
    };
    CreditSendError::identity_transfer(&payer, error)
}

/// How many times a top-up's lock is sent again as a new transition when the network answers
/// "already in the cache" ([`is_cached_duplicate`]).
const SAME_TRANSITION_RETRIES: u16 = 2;

/// How many model pictures the Workshop keeps to draw — a collection page's worth.
const WORKSHOP_PICTURES: usize = 64;

/// A model's picture as stored, by its key.
struct WorkshopPicture {
    key: String,
    bytes: Arc<[u8]>,
    deflated: bool,
}

/// Why a Platform read was not made ([`Chain::ready`]). Not shown as it is: a caller that
/// answers the UI says [`evolite_api::CoreError::NotSynced`] for it.
pub const NOT_READY: &str =
    "the masternode lists are not in yet: Platform's proofs cannot be checked";

const KEY_REFUSAL: &str = "identity key or signature refused";

/// Whether Platform refused a transition for a key or its signature: a key disabled or
/// missing there, a purpose or level it does not allow, a revision behind, a signature that does
/// not check — what a key set changed in another app looks like. By the consensus errors' names
/// and their words (rs-dpp 575d961).
pub fn about_keys(text: &str) -> bool {
    const NAMES: [&str; 9] = [
        "PublicKeyIsDisabled",
        "IdentityPublicKeyIsDisabled",
        "InvalidSignaturePublicKeyPurpose",
        "InvalidSignaturePublicKeySecurityLevel",
        "InvalidStateTransitionSignature",
        "MissingPublicKey",
        "InvalidIdentityRevision",
        "WrongPublicKeyPurpose",
        "PublicKeySecurityLevelNotMet",
    ];
    const WORDS: [&str; 7] = [
        " is disabled",
        "invalid state transition signature",
        "doesn't exist",
        "has invalid revision",
        "invalid public key purpose",
        "invalid identity key purpose",
        "invalid public key security level",
    ];
    let lower = text.to_lowercase();
    text == KEY_REFUSAL
        || NAMES.iter().any(|n| text.contains(n))
        || (lower.contains("key") || lower.contains("signature") || lower.contains("revision"))
            && WORDS.iter().any(|w| lower.contains(w))
}

/// 5.1: the network runs a Platform protocol newer than this build knows, as the SDK says it —
/// a node's answer it could not read ([`dash_sdk::error::StaleNodeError::NewerProtocolVersion`]),
/// or the request's end once every node answered so (`Error::Config`, «update the SDK»). The
/// SDK says it only once a proved answer showed the newer version. `(network, known)`, from our
/// error's text (every Platform failure reaches the core as text).
pub fn newer_protocol(text: &str) -> Option<(u32, u32)> {
    fn number_after(text: &str, marker: &str) -> Option<u32> {
        let rest = &text[text.find(marker)? + marker.len()..];
        let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
        digits.parse().ok()
    }
    // `StaleNodeError::NewerProtocolVersion`.
    if text.contains("newer than this SDK knows (") {
        return Some((
            number_after(text, "a network at protocol version ")?,
            number_after(text, "newer than this SDK knows (")?,
        ));
    }
    // `Error::into_exhausted_error`'s `Config`.
    if text.contains("this SDK knows protocol versions up to ") {
        return Some((
            number_after(text, "the network runs protocol version ")?,
            number_after(text, "this SDK knows protocol versions up to ")?,
        ));
    }
    None
}

/// The SDK's own error for an answer of a network on `network` that this build (`known`) could
/// not read, as platform-wallet passes it on and we keep it (text): for the core's tests.
#[cfg(any(test, feature = "test-support"))]
pub fn newer_protocol_error_text(network: u32, known: u32) -> String {
    let stale = dash_sdk::Error::StaleNode(dash_sdk::error::StaleNodeError::NewerProtocolVersion {
        supported_protocol_version: known,
        network_protocol_version: network,
        error: Box::new(drive_proof_verifier::Error::ResponseDecodeError {
            error: "unknown element type".into(),
        }),
    });
    platform_wallet::PlatformWalletError::Sdk(stale).to_string()
}

#[cfg(test)]
mod newer_protocol_tests {
    /// A node's answer this build could not read, the network proved on 16: the SDK's own error,
    /// as platform-wallet passes it on. Mutant: `newer_protocol` → `None` → the core's test of
    /// «evolite is out of date» goes red too.
    #[test]
    fn the_sdks_newer_protocol_error_is_read() {
        let text = super::newer_protocol_error_text(16, 15);
        assert_eq!(super::newer_protocol(&text), Some((16, 15)), "{text}");
        // Every node answered so: the SDK's last word (`into_exhausted_error`, crate-private).
        let exhausted = dash_sdk::Error::Config(
            "the network runs protocol version 16, and this SDK knows protocol versions up to 15: \
             it cannot read every answer of the newer version, and could read no answer to this \
             request; update the SDK to a release that knows protocol version 16"
                .into(),
        )
        .to_string();
        assert_eq!(
            super::newer_protocol(&exhausted),
            Some((16, 15)),
            "{exhausted}"
        );
        // A node behind, or any other failure: not «out of date».
        let behind = dash_sdk::Error::StaleNode(dash_sdk::error::StaleNodeError::ProtocolVersion {
            expected_protocol_version: 15,
            received_protocol_version: 14,
        })
        .to_string();
        assert_eq!(super::newer_protocol(&behind), None, "{behind}");
        assert_eq!(super::newer_protocol(super::NOT_READY), None);
    }
}

/// The network has this very transition in its cache of seen ones (gRPC `AlreadyExists`, "tx
/// already exists in cache"): it said nothing of whether Platform took it.
pub fn is_cached_duplicate(error: &platform_wallet::PlatformWalletError) -> bool {
    matches!(
        error,
        platform_wallet::PlatformWalletError::Sdk(dash_sdk::Error::AlreadyExists(_))
    )
}

/// Platform answered "already taken" for a lock whose block has a ChainLock, and platform-wallet
/// could not keep that as "taken, consumption unknown": its SQLite store does not attest
/// `WALLET_RESTORE`, which that record requires (platform-wallet 575d961,
/// `mark_asset_lock_consumption_unknown` in `asset_lock/tracking.rs:348`, called from
/// `identity/orchestration.rs:379`;, seen on testnet). The answer is otherwise lost
/// in a generic "failed to persist state"; Core finality is proved, Platform took the lock.
pub fn is_taken_with_chain_lock(error: &platform_wallet::PlatformWalletError) -> bool {
    matches!(
        error,
        platform_wallet::PlatformWalletError::Persistence(why)
            if why.contains("asset-lock reconciliation requires persistence capabilities")
    )
}

/// The answer when a name was not started because the identity's credits could not be read
/// the core passes it on as is (`identity_failure`, `core_failure`).
pub fn name_credits_unknown_text() -> &'static str {
    tr!("The identity's credits are not read yet: nothing is charged until they are")
}

/// Whether a name may start: `needed` duffs ([`evolite_api::Fees::name_credits_needed`])
/// against `credits`, in credits as Platform keeps them. Unknown credits refuse as well: the
/// preorder would be charged at the risk of a domain refused. The word "insufficient" makes it
/// `CoreError::NotEnough`, as the same words from Platform do.
pub fn name_credits_gate(credits: Option<u64>, needed: evolite_api::Duffs) -> Result<(), String> {
    let credits = credits.ok_or(name_credits_unknown_text())?;
    let needed = u64::try_from(needed)
        .unwrap_or(u64::MAX)
        .saturating_mul(1000);
    if credits < needed {
        return Err(format!(
            "insufficient credits for a name: {credits} of {needed}"
        ));
    }
    Ok(())
}

/// `write`, only after [`name_credits_gate`] allows it: nothing is sent otherwise.
pub async fn gated_write<W>(
    credits: Option<u64>,
    needed: evolite_api::Duffs,
    write: W,
) -> Result<(), String>
where
    W: std::future::Future<Output = Result<(), String>>,
{
    name_credits_gate(credits, needed)?;
    write.await
}

/// The answer to a top-up whose lock Platform already took but that cannot be confirmed yet;
/// the core passes it on as is (`identity_failure`).
pub fn awaiting_chain_lock_text() -> &'static str {
    tr!(
        "Platform has already taken these DASH, most likely on the earlier attempt, so the credits should already be on the identity. evolite will confirm it once their block gets a ChainLock, usually within a few minutes: then press “Check again”. No new money is needed"
    )
}

/// The answer to a top-up whose lock Platform proved taken on an earlier attempt: done, but the
/// credits did not grow on this one, so the interface does not say "Credits added". The core
/// passes it on as is (`identity_failure`); the interface shows it as done, not as an error
/// (the same text in `evolite-ui` `screens/identity.rs`, `TOP_UP_SETTLED`).
pub fn top_up_settled_text() -> &'static str {
    tr!(
        "Platform says it took these DASH on an earlier attempt, so the credits are already on the identity. No new money is needed"
    )
}

/// The answer when the identity a cut-short top-up was for is not among the found ones yet.
pub fn top_up_identity_unknown_text() -> &'static str {
    tr!(
        "The identity of this top-up is not found yet — wait until the search for the phrase's identities finishes"
    )
}

/// One recipient of a Core payment: its address and amount. `all`: the row «All»
/// (UC-2) — at least `amount` (the rest less the fee shown), with chosen coins all of them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recipient {
    pub to: Address,
    pub amount: u64,
    pub all: bool,
}

/// One recipient as the core asks for it: an address, or a DashPay contact with the
/// address its preview showed (`shown`) and its addresses paid before (`paid`, `contact_paid`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Payee {
    Address(Recipient),
    Contact {
        to: Identifier,
        shown: String,
        paid: Vec<String>,
        amount: u64,
        all: bool,
    },
}

/// А-2: the largest signed payment sent — Dash Core's `MAX_STANDARD_TX_SIZE`. Above
/// it the network would not relay it: abandoned, nothing sent.
pub const MAX_SIGNED_SIZE: usize = 100_000;

/// А-2: what a payment too large is refused with, before the password or after signing.
pub fn too_large_text() -> &'static str {
    tr!("The payment is too large — remove recipients or coins")
}

/// А-1: whether a signed payment's `outputs` (script, value) pay `recipients` as
/// asked. BIP-69 orders the outputs, so they are matched by script, never by place:
/// - each recipient's script (a script twice, R-4: its rows summed) gets exactly its amount —
///   a group with the row «All», at least that;
/// - every other output is `ours` (the change), and there is one at most;
/// - no more outputs than recipients and the change.
///
/// Anything else is a payment nobody asked for: abandoned, nothing sent.
pub fn pays_as_asked(
    outputs: &[(key_wallet::dashcore::ScriptBuf, u64)],
    recipients: &[Recipient],
    ours: impl Fn(&key_wallet::dashcore::ScriptBuf) -> bool,
) -> bool {
    if recipients.is_empty() || outputs.len() > recipients.len() + 1 {
        return false;
    }
    let mut asked: Vec<(key_wallet::dashcore::ScriptBuf, u64, bool)> = Vec::new();
    for r in recipients {
        let script = r.to.script_pubkey();
        match asked.iter_mut().find(|(s, ..)| *s == script) {
            Some((_, sum, all)) => {
                *sum = sum.saturating_add(r.amount);
                *all |= r.all;
            }
            None => asked.push((script, r.amount, r.all)),
        }
    }
    let each_paid = asked.iter().all(|(script, sum, all)| {
        let paid: u64 = outputs
            .iter()
            .filter(|(s, _)| s == script)
            .map(|(_, v)| *v)
            .sum();
        paid == *sum || (*all && paid >= *sum)
    });
    let others: Vec<_> = outputs
        .iter()
        .filter(|(s, _)| !asked.iter().any(|(a, ..)| a == s))
        .collect();
    each_paid && others.len() <= 1 && others.iter().all(|(s, _)| ours(s))
}

/// A Core payment handed to the network.
pub struct Paid {
    pub txid: String,
    pub fee: u64,
    /// What the recipient gets: the amount asked, or with «Max» of chosen coins what is left of
    /// them after the fee.
    pub sent: u64,
    /// The broadcaster saw the network accept it; `false`: maybe sent, not resent.
    pub relayed: bool,
}

/// A payment of `amount` to `to`, not yet funded: of final coins only (in a block or
/// InstantSend-locked), as an InstantSend lock of this payment needs them too (R-5).
///
/// At `fee_rate` duffs per kB when given (a Core payment to an address, the advanced
/// features on); else the normal rate, the builder's own.
pub fn payment_builder(to: &Address, amount: u64, fee_rate: Option<u64>) -> TransactionBuilder {
    multi_payment_builder(
        &[Recipient {
            to: to.clone(),
            amount,
            all: false,
        }],
        fee_rate,
    )
}

/// [`Payment_builder`] with an output for each recipient (one transaction, one fee,
/// R-2); a recipient twice is two outputs (R-4).
pub fn multi_payment_builder(
    recipients: &[Recipient],
    fee_rate: Option<u64>,
) -> TransactionBuilder {
    let builder = recipients
        .iter()
        .fold(TransactionBuilder::new().require_final_inputs(), |b, r| {
            b.add_output(&r.to, r.amount)
        });
    match fee_rate {
        Some(rate) => builder.set_fee_rate(
            key_wallet::wallet::managed_wallet_info::fee::FeeRate::new(rate),
        ),
        None => builder,
    }
}

/// R-7: whether a payment signed with `fee` pays more than the `shown` «at most» —
/// with change up to the dust limit that goes to the fee allowed (the architect: else a payment
/// whose change is dust would be refused each time though nothing changed).
pub fn fee_grew(fee: u64, shown: Option<u64>) -> bool {
    shown.is_some_and(|shown| fee > shown.saturating_add(evolite_api::coin_plan::DUST as u64))
}

/// R-7: what a payment whose fee grew past the one shown is refused with.
pub fn fee_changed_text() -> &'static str {
    tr!("The fee changed — check the payment again")
}

/// The coins [`Chain::with_final_coins`] froze, with how many builds hold each.
type Frozen = HashMap<key_wallet::dashcore::OutPoint, u32>;

/// The coins one build froze, thawed when it ends: at once on the normal path
/// ([`Thaw::now`]), and from `drop` when the build's future is dropped or panics — a short task
/// on the runtime, as the wallet's lock is async (SPV item 3, review). Without one
/// they stayed frozen until a restart.
struct Thaw {
    wallet: Option<PlatformWallet>,
    held: Arc<Mutex<Frozen>>,
    frozen: Vec<key_wallet::dashcore::OutPoint>,
}

impl Thaw {
    async fn now(mut self) {
        if let Some(wallet) = self.wallet.take() {
            thaw_in(&wallet, &self.held, &self.frozen).await;
        }
    }
}

impl Drop for Thaw {
    fn drop(&mut self) {
        let Some(wallet) = self.wallet.take() else {
            return;
        };
        if self.frozen.is_empty() {
            return;
        }
        let (held, frozen) = (self.held.clone(), std::mem::take(&mut self.frozen));
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move { thaw_in(&wallet, &held, &frozen).await });
        }
    }
}

async fn thaw_in(
    wallet: &PlatformWallet,
    held: &Mutex<Frozen>,
    frozen: &[key_wallet::dashcore::OutPoint],
) {
    if frozen.is_empty() {
        return;
    }
    let mut state = wallet.state_mut().await;
    let mut held = held.lock().unwrap_or_else(|e| e.into_inner());
    crate::convert::thaw(&mut state.core_wallet, frozen, &mut held);
}

impl Chain {
    /// Writes the address pools of `wallet`'s coin-bearing accounts to the store, with which
    /// addresses are used: platform-wallet writes a pool only when it registers the
    /// account, so the store's table ended at the first gap window (index 0–29), every later
    /// change address unknown to the history after a restart and every used flag lost. The
    /// store upserts the rows and keeps `used` once set. A failed write is journaled; the next
    /// one writes the whole pools again.
    pub async fn save_pools(&self, wallet: &PlatformWallet) {
        let Some(store) = self
            .persister
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
        else {
            return;
        };
        let pools = crate::convert::pool_entries(&wallet.state().await.core_wallet);
        if pools.is_empty() {
            return;
        }
        if let Err(e) = registration::write_pool_snapshot(store, wallet.wallet_id(), pools).await {
            crate::diag::platform_failed("save_pools", &e);
        }
    }

    /// M1: coins key-wallet credited outside a new record
    /// ([`crate::convert::coins_of_owed`]) to the store, so a restart has them; the store
    /// finds their account by the address (the pools first, [`Self::save_pools`]). Whether the
    /// store took them (: what is owed is let go only then); no store open: not taken.
    pub async fn save_coins(&self, id: WalletId, coins: Vec<key_wallet::Utxo>) -> bool {
        let Some(store) = self
            .persister
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
        else {
            return false;
        };
        if coins.is_empty() {
            return true;
        }
        let changeset = platform_wallet::changeset::PlatformWalletChangeSet {
            core: Some(platform_wallet::changeset::CoreChangeSet {
                new_utxos: coins,
                ..Default::default()
            }),
            ..Default::default()
        };
        let saved = tokio::task::spawn_blocking(move || {
            use platform_wallet::changeset::PlatformWalletPersistence;
            store.store(id, changeset).map_err(|e| format!("{e:?}"))
        })
        .await;
        match saved {
            Ok(Ok(())) => true,
            Ok(Err(e)) => {
                crate::diag::platform_failed("save_coins", &e);
                false
            }
            Err(_) => false,
        }
    }

    /// Whether the InstantLock of `txid` was verified in this run (R-1).
    /// The wallet's stored records, as the core last read them.
    pub fn set_stored_history(
        &self,
        records: Arc<Vec<key_wallet::managed_account::transaction_record::TransactionRecord>>,
    ) {
        if let Err(error) = self.reconcile_shared(&records) {
            crate::diag::platform_failed("shared_reserve", &format!("{error:?}"));
        }
        *self
            .stored_history
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = records;
    }

    /// The wallet's stored records, as the core last read them.
    pub fn stored_history(
        &self,
    ) -> Arc<Vec<key_wallet::managed_account::transaction_record::TransactionRecord>> {
        self.stored_history
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn instant_lock_verified(&self, txid: &key_wallet::dashcore::Txid) -> bool {
        self.instant_locks.contains(txid)
    }

    /// Runs `build` (one of platform-wallet's own builders) with the coins that are not final
    /// frozen (SPV item 3, [`crate::convert::freeze_unfinal`]), and frees them after, whatever it
    /// answered (AC-T3.4). `keep_trusted`: a payment to a contact may take our own change.
    pub async fn with_final_coins<T>(
        &self,
        wallet: &platform_wallet::PlatformWallet,
        keep_trusted: bool,
        build: impl std::future::Future<Output = T>,
    ) -> T {
        let _spending = self.proposal_spend.read().await;
        let frozen = {
            let mut state = wallet.state_mut().await;
            let (confirmed, is_verified, is_unverified) =
                crate::convert::finality_counts(&state.core_wallet, |txid| {
                    self.instant_lock_verified(txid)
                });
            let mut held = self.frozen.lock().unwrap_or_else(|e| e.into_inner());
            let frozen = crate::convert::freeze_unfinal(
                &mut state.core_wallet,
                |txid| self.instant_lock_verified(txid),
                keep_trusted,
                &self.collateral(),
                &mut held,
            );
            // Counts of coins only. Only a payment to a contact keeps our
            // own change; every other build is an asset lock.
            crate::diag::record(crate::diag::Record::FinalCoins {
                build: if keep_trusted {
                    "contact_pay"
                } else {
                    "asset_lock"
                },
                confirmed,
                is_verified,
                is_unverified,
                frozen: frozen.len() as u32,
            });
            frozen
        };
        // Thawed however the build ends: a panic in it or its future dropped (a timeout, a
        // cancelled task) thaws from the guard's drop (review).
        let guard = Thaw {
            wallet: Some(wallet.clone()),
            held: self.frozen.clone(),
            frozen,
        };
        let answer = build.await;
        guard.now().await;
        answer
    }

    /// The bytes of `txid`'s InstantLock verified in this run, while kept (: the wallet
    /// keeps its own across a restart).
    pub fn instant_lock_bytes(&self, txid: &key_wallet::dashcore::Txid) -> Option<Vec<u8>> {
        self.instant_locks.bytes(txid)
    }

    pub fn status(&self) -> SyncStatus {
        let status = self
            .status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        // The training peers serve Core headers and filters only: there are no masternode
        // lists to ask them for, and the demo's Platform reads go to its own in-process
        // peer, which needs none. So the stage is done by construction. Without this the
        // live reporter's masternode manager keeps the wallet «syncing» until its QRInfo
        // timeout, and «Check and send» stays disabled for a minute or more.
        #[cfg(feature = "credit-demo")]
        if self.demo.is_some() {
            return SyncStatus {
                masternodes: Some(crate::sync::Stage {
                    height: 1,
                    target: 1,
                    done: true,
                }),
                ..status
            };
        }
        status
    }

    /// (A): what this run knows of each wallet's pool passes — the last success and
    /// the failures in a row since — for the chain that follows a wallet switch. In memory only:
    /// after a restart a pool is «not known» until a pass (r2).
    pub fn pool_counts(&self) -> PoolCounts {
        let status = self.status.lock().unwrap_or_else(|e| e.into_inner());
        PoolCounts {
            passed: status.pool_passed.clone(),
            failed: status.pool_failed.clone(),
            waited: status.pool_waited.clone(),
        }
    }

    /// (A): takes on what the chain before knew of each wallet's pool passes, so a
    /// wallet switch does not start its count over (: three failures, each after a
    /// switch, each counted as the first).
    pub fn carry_pool_counts(&self, counts: PoolCounts) {
        let mut status = self.status.lock().unwrap_or_else(|e| e.into_inner());
        status.pool_passed.extend(counts.passed);
        status.pool_failed.extend(counts.failed);
        status.pool_waited.extend(counts.waited);
    }

    /// The open wallet's own synced height (none: no wallet open), which says whether
    /// its coins are known ([`crate::convert::coins_known`]).
    pub fn note_wallet_synced(&self, height: Option<u32>) {
        self.status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .note_wallet_synced(height);
    }

    /// Opens the store at `store` and restores the wallets saved there, before the SPV client
    /// starts: the manager is in [`Self::manager`] from then on.
    async fn open_store(
        &self,
        paths: &ChainPaths,
        handler: Arc<dyn PlatformEventHandler>,
    ) -> Result<Arc<Manager>, String> {
        let store = paths.store.as_path();
        // One persister per file: an open store is taken, never opened again.
        debug_assert!(!self.store_open(), "the store is open already");
        // The context provider needs the manager's SPV client, the manager needs the SDK:
        // the SDK is built with a placeholder and gets ours once the manager exists.
        let builder = sdk_builder(crate::network::current());
        #[cfg(feature = "credit-demo")]
        let builder = if self.demo.is_some() {
            SdkBuilder::new(Default::default()).with_network(crate::network::dash())
        } else {
            builder
        };
        let sdk = builder
            .with_context_provider(NotYet)
            .build()
            .map_err(|e| e.to_string())?;
        if let Some(dir) = store.parent() {
            crate::folders::create(dir).map_err(|e| e.to_string())?;
        }
        // The record and the claims are read in `load_from_persistor` below: before the SPV
        // client starts.
        let opened = SqlitePersister::open(SqlitePersisterConfig::new(store.to_path_buf()));
        // Kept through the tries to start again, so the words on screen do not blink.
        self.status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .folder_refused = opened
            .as_ref()
            .err()
            .and_then(crate::store_refusal::refused);
        self.load_shared_reserve(&paths.held_since)
            .map_err(|_| "Shared registration reservations unavailable".to_string())?;
        self.load_proposal_reserve(paths.core_node.parent());
        let persister = Arc::new(crate::store::Store::new(
            opened.map_err(|e| e.to_string())?,
            store.to_path_buf(),
        ));
        *self.held_since.lock().unwrap_or_else(|e| e.into_inner()) = Some(paths.held_since.clone());
        if let Some(dir) = store.parent() {
            self.set_registration_claims_path(dir.join("registration-claims.json"));
        }
        let manager = Arc::new(PlatformWalletManager::new(
            Arc::new(sdk),
            persister.clone(),
            handler,
        ));
        // C5: the network's contracts, shared by its wallets, beside the SPV data.
        let contracts = self
            .contracts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_or_insert_with(|| {
                Arc::new(crate::platform::contracts::ContractCache::new(
                    crate::platform::contracts::path_beside_spv(&paths.spv),
                ))
            })
            .clone();
        // Its rows say the network's protocol, as this manager's SDK sees it.
        let sdk = manager.sdk_arc();
        let protocol: crate::platform::contracts::ProtocolNow =
            Box::new(move || sdk.protocol_version_number());
        #[cfg(feature = "credit-demo")]
        let protocol = if self.demo.is_some() {
            // The offline peer has one fixed protocol. The cache must not retain
            // the SDK (whose provider owns this same cache) after the demo closes.
            let fixed = protocol();
            Box::new(move || fixed) as crate::platform::contracts::ProtocolNow
        } else {
            protocol
        };
        contracts.set_protocol(protocol);
        // Platform 5.1: refused (another network, or proofs off), the SDK would keep its earlier
        // provider and check proofs against it — the store does not open then.
        let loaded = async {
            manager
                .sdk()
                .set_context_provider(SpvContextProvider::new(
                    manager.spv_arc(),
                    self.status.clone(),
                    Some(contracts),
                ))
                .map_err(|e| e.to_string())?;
            manager
                .load_from_persistor()
                .await
                .map_err(|e| e.to_string())?;
            #[cfg(test)]
            if self.mismatch_next_balance.swap(false, Ordering::Relaxed) {
                use key_wallet::wallet::WalletCoreBalance;
                let id = manager.wallet_ids().await[0];
                let wallet = manager.get_wallet(&id).await.expect("loaded test wallet");
                let mut state = wallet.state_mut().await;
                let b = state.core_wallet.balance;
                // Preserve the total. Only a per-bucket check can detect this.
                state.core_wallet.balance = WalletCoreBalance::new(
                    b.confirmed() - 1,
                    b.unconfirmed() + 1,
                    b.immature(),
                    b.locked(),
                );
            }
            verify_loaded_balances(&manager).await
        }
        .await;
        if let Err(error) = loaded {
            // Only this attempt owns the file. The SDK may retain handles after the
            // manager drops, so release the SQLite persister explicitly.
            tear_down(&manager).await;
            close(Some(persister));
            return Err(error);
        }
        // What the store has is shown at once: the SPV client opens the stored headers and
        // filters next, which takes far longer. What needs the client waits for
        // [`Self::running`]; what needs proofs, for the masternode lists.
        let mut slot = self.manager.lock().await;
        *self.persister.lock().unwrap_or_else(|e| e.into_inner()) = Some(persister);
        *slot = Some(manager.clone());
        self.store_open.store(true, Ordering::Relaxed);
        Ok(manager)
    }

    /// Opens the store (unless [`Self::open`] did) and starts the SPV client; does nothing when
    /// already running. A failed start releases the store. An unfinished stop keeps its
    /// runtime and store until the next try can finish joining it.
    pub async fn start(
        &self,
        paths: &ChainPaths,
        publish: Arc<dyn Fn(&SyncStatus) + Send + Sync>,
    ) -> Result<(), String> {
        let _one = self.starting.lock().await;
        let previous = self
            .client
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if previous.as_ref().is_some_and(Client::running) {
            return Ok(());
        }
        let reporter = Reporter::new(self.status.clone(), publish)
            .with_instant_locks(self.instant_locks.clone())
            .with_pool_retry(self.pool_retry.clone());
        if let Some(previous) = previous {
            // Background sync has ended, but the SDK still owns the client. A timed-out
            // stop must be joined on this same runtime before any replacement starts.
            if let Err(error) = previous.stop().await {
                reporter.update(|s| {
                    s.phase = Phase::Error;
                    s.error = Some(error.clone());
                });
                return Err(error);
            }
            *self.client.lock().unwrap_or_else(|e| e.into_inner()) = None;
        }
        reporter.update(|s| {
            s.phase = Phase::Starting;
            s.error = None;
            s.begin_run();
        });
        let started = std::time::Instant::now();
        let result = async {
            // "Own node": that node alone, or no sync at all — never DNS seeds instead.
            let own = crate::node::load(&paths.core_node)
                .map_err(|_| tr!("The file could not be read or written"))?;
            reporter.update(|s| s.core_node = own.clone());
            let peer = match &own {
                Some(address) => Some(crate::node::resolve(address).await?),
                None => None,
            };
            let handler: Arc<dyn PlatformEventHandler> = Arc::new(reporter.clone());
            // A store opened ahead is this wallet's: its handler reports to the same
            // status as `reporter` would.
            let opened = self
                .manager
                .lock()
                .await
                .clone()
                .filter(|_| self.store_open());
            let manager = match opened {
                Some(manager) => manager,
                None => self.open_store(paths, handler).await?,
            };
            let config = client_config(crate::network::dash(), paths.spv.clone(), peer);
            let runtime = manager.spv_arc();
            let spawned = runtime
                .start_and_spawn(config, || true)
                .await
                .map_err(|e| e.to_string())?;
            spawned
                .then_some(runtime)
                .ok_or_else(|| "SPV client owner released".to_owned())
        }
        .await;
        match result {
            Ok(runtime) => {
                *self.client.lock().unwrap_or_else(|e| e.into_inner()) = Some(Client::Spv(runtime));
                // How long the start took: the store opened and the client spawned.
                crate::diag::record(crate::diag::Record::SpvStart {
                    storage_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
                });
                Ok(())
            }
            Err(error) => {
                self.let_store_go().await;
                reporter.update(|s| {
                    s.phase = Phase::Error;
                    s.error = Some(error.clone());
                });
                Err(error)
            }
        }
    }

    /// Started: the store is open and the SPV client runs.
    pub fn running(&self) -> bool {
        self.client
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .is_some_and(Client::running)
    }

    /// The store is open and its wallets loaded, the SPV client maybe still starting: what the
    /// store has (identities, balances, history) can be read.
    pub fn store_open(&self) -> bool {
        self.store_open.load(Ordering::Relaxed)
    }

    /// A store opened for a client that did not start is let go as a stop lets it go,
    /// wallets and all: the next try opens it anew (one persister per file), and the open
    /// wallet goes into that one.
    pub async fn let_store_go(&self) {
        if !self.store_open.swap(false, Ordering::Relaxed) {
            return;
        }
        let manager = self.manager.lock().await.take();
        *self.client.lock().unwrap_or_else(|e| e.into_inner()) = None;
        if let Some(manager) = manager {
            let store = self.let_persister_go();
            tear_down(&manager).await;
            close(store);
        }
    }

    /// The store at `paths` opened alone, ahead of the SPV client: what it has is read
    /// at once while the client still waits for the chain before it to let the shared SPV files
    /// go. [`Self::start`] then takes this store. Nothing when open, running or retired; a
    /// failure leaves the opening to [`Self::start`].
    pub async fn open(
        &self,
        paths: &ChainPaths,
        publish: Arc<dyn Fn(&SyncStatus) + Send + Sync>,
    ) -> Result<(), String> {
        let _one = self.starting.lock().await;
        if self.running() || self.store_open() || self.retired() {
            return Ok(());
        }
        let reporter = Reporter::new(self.status.clone(), publish)
            .with_instant_locks(self.instant_locks.clone())
            .with_pool_retry(self.pool_retry.clone());
        self.open_store(paths, Arc::new(reporter)).await.map(|_| ())
    }

    /// The first half of [`Self::start`] alone: the store at `paths` open, no SPV client.
    #[cfg(any(test, feature = "test-support"))]
    pub async fn open_store_only(&self, paths: &ChainPaths) -> Result<(), String> {
        self.open(paths, Arc::new(|_: &SyncStatus| {})).await
    }

    /// Its core is replaced by another: a start of this chain still waiting in line is not
    /// made (the next chain's start waits behind it).
    pub fn retire(&self) {
        self.retired.store(true, Ordering::Relaxed);
    }

    pub fn retired(&self) -> bool {
        self.retired.load(Ordering::Relaxed)
    }

    /// Sets the sync status as dash-spv would report it (tests: there is no SPV client).
    #[cfg(any(test, feature = "test-support"))]
    pub fn set_status(&self, change: impl FnOnce(&mut SyncStatus)) {
        change(&mut self.status.lock().unwrap_or_else(|e| e.into_inner()));
    }

    #[cfg(any(test, feature = "test-support", feature = "credit-demo"))]
    fn mark_offline_running(&self) -> Arc<AtomicBool> {
        let running = Arc::new(AtomicBool::new(true));
        *self.client.lock().unwrap_or_else(|e| e.into_inner()) =
            Some(Client::Offline(running.clone()));
        running
    }

    /// A headless client's liveness, independent of the status its callbacks report.
    #[cfg(any(test, feature = "test-support"))]
    pub fn mark_running_for_test(&self) -> Arc<AtomicBool> {
        self.mark_offline_running()
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn set_workshop_fixture_for_test(
        &self,
        fixture: Option<Arc<crate::workshop_read::WorkshopFixture>>,
    ) {
        *self
            .workshop_fixture
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = fixture;
    }

    /// Makes [`Chain::registration_listed`] answer as the checked list would (tests only).
    #[cfg(any(test, feature = "test-support"))]
    pub fn set_registration_listed_for_test(
        &self,
        listed: Option<(evolite_api::MasternodeKind, Option<String>)>,
    ) {
        *self
            .registration_listed_for_test
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(listed);
    }

    /// Makes [`Chain::registration_prepared_collateral`] return `prepared` for its outpoint (tests
    /// only).
    #[cfg(any(test, feature = "test-support"))]
    pub fn set_registration_prepared_for_test(
        &self,
        prepared: Option<crate::registration::PreparedCollateral>,
    ) {
        *self
            .registration_prepared_for_test
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = prepared;
    }

    /// A start is coming (off the core's loop): the status says so at once, and no longer
    /// the error of a try before.
    pub fn mark_starting(&self) {
        #[cfg(any(test, feature = "test-support"))]
        self.starts.fetch_add(1, Ordering::Relaxed);
        let mut s = self.status.lock().unwrap_or_else(|e| e.into_inner());
        if !self.running() {
            s.phase = Phase::Starting;
            s.error = None;
        }
    }

    pub async fn manager(&self) -> Result<Arc<Manager>, String> {
        self.manager
            .lock()
            .await
            .clone()
            .ok_or_else(|| "the chain is not started".to_owned())
    }

    /// The checked masternode list summaries, or a test's injected list when offline.
    pub(super) async fn masternode_list_summaries(
        &self,
    ) -> Option<Vec<platform_wallet::masternode::MasternodeListSummary>> {
        #[cfg(test)]
        if let Some(list) = self
            .test_masternode_list
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
        {
            return Some(list);
        }
        match self.manager().await {
            Ok(manager) => manager.spv().masternode_list_summaries().await,
            Err(_) => None,
        }
    }

    #[cfg(test)]
    pub(super) fn set_test_masternode_list(
        &self,
        list: Vec<platform_wallet::masternode::MasternodeListSummary>,
    ) {
        *self
            .test_masternode_list
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(list);
    }

    /// The public key of BIP44 account 0 of Core of wallet `id`, as platform-wallet
    /// keeps it (no private key read): `xpub…` on mainnet, `tpub…` on testnet. `None`: not
    /// loaded yet.
    pub async fn account_xpub(&self, id: &WalletId) -> Option<String> {
        let manager = self.manager().await.ok()?;
        let wallets = manager.wallet_manager_arc();
        let wallets = wallets.read().await;
        let wallet = wallets.get_wallet(id)?;
        let account = wallet.accounts.standard_bip44_accounts.get(&0)?;
        Some(account.account_xpub.to_string())
    }

    /// The wallet of `seed` (: the phrase's with its passphrase): the one saved in the
    /// store if it is there (no rescan), otherwise a new entry scanned from `birth_height`.
    pub async fn open_wallet(
        &self,
        seed: &[u8; 64],
        birth_height: u32,
    ) -> Result<(WalletId, Arc<PlatformWallet>), String> {
        let manager = self.manager().await?;
        let id = wallet_id_of(seed)?;
        if let Some(wallet) = manager.get_wallet(&id).await {
            self.open_refusal_account(&wallet, seed).await;
            // A wallet restored from the store, before its first sync.
            self.mark_funding_keys_used(&wallet).await;
            // Keep the original observation times for restored spends and expire those due.
            self.hold_stored_spends(&wallet).await;
            self.hold_proposal_change(&wallet).await;
            return Ok((id, wallet));
        }
        let wallet = manager
            .create_wallet_from_seed_bytes(
                crate::network::dash(),
                seed,
                WalletAccountCreationOptions::Default,
                Some(birth_height),
            )
            .await
            .map_err(|e| e.to_string())?;
        self.open_refusal_account(&wallet, seed).await;
        // What the running client did before was for no wallet; this one's own pass
        // decides from now on.
        self.status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .wallet_attached();
        // A wallet made now has nothing used yet; marked all the same, the one rule.
        self.mark_funding_keys_used(&wallet).await;
        self.hold_proposal_change(&wallet).await;
        Ok((wallet.wallet_id(), wallet))
    }

    /// SPV item 2a: the time in the tip's header (seconds since 1970), while the client runs.
    pub async fn tip_block_time(&self) -> Option<u32> {
        let manager = self.manager().await.ok()?;
        manager.spv_arc().tip_block_time().await
    }

    /// The Core nodes connected now, each as the masternode list knows it.
    pub async fn core_peers(&self) -> Vec<evolite_api::NodeInfo> {
        use platform_wallet::spv::SpvPeerNodeType;
        let Ok(manager) = crate::turn::timed("core_peers_manager", self.manager()).await else {
            return Vec::new();
        };
        let spv = manager.spv_arc();
        let mut peers: Vec<_> = crate::turn::timed("core_peers_connected", spv.connected_peers())
            .await
            .into_iter()
            .map(|p| evolite_api::NodeInfo {
                address: p.address.to_string(),
                role: match p.node_type {
                    SpvPeerNodeType::Unknown => evolite_api::NodeRole::Unknown,
                    SpvPeerNodeType::Normal => evolite_api::NodeRole::Regular,
                    SpvPeerNodeType::Masternode => evolite_api::NodeRole::Masternode,
                    SpvPeerNodeType::Evonode => evolite_api::NodeRole::Evonode,
                },
                banned_until: None,
            })
            .collect();
        peers.sort_by(|a, b| a.address.cmp(&b.address));
        peers
    }

    /// The DAPI nodes the SDK may ask, those held off after a bad answer marked with
    /// until when. Evonodes all: Platform runs on them.
    pub async fn dapi_nodes(&self) -> Vec<evolite_api::NodeInfo> {
        let Ok(sdk) = self.sdk().await else {
            return Vec::new();
        };
        let mut nodes: Vec<_> = sdk
            .address_list()
            .ban_info()
            .into_iter()
            .map(|n| evolite_api::NodeInfo {
                address: n.uri,
                role: evolite_api::NodeRole::Evonode,
                banned_until: n
                    .banned
                    .then(|| n.banned_until.map(|t| t.timestamp()))
                    .flatten(),
            })
            .collect();
        nodes.sort_by(|a, b| a.address.cmp(&b.address));
        nodes
    }

    /// The SDK: Platform queries and state transitions, proofs checked with our quorum keys.
    pub async fn sdk(&self) -> Result<Arc<dash_sdk::Sdk>, String> {
        Ok(self.manager().await?.sdk_arc())
    }

    /// The network's protocol as a proved, signed answer showed it — learned now with
    /// one proved read (the current epoch) when this run has none yet. The SDK learns it from any
    /// proved answer, but a check that read nothing proved before (credits from the store) found
    /// it unknown and said «wait for the sync» long after the sync. `None` only when the read
    /// failed.
    pub async fn known_protocol(&self, sdk: &dash_sdk::Sdk) -> Option<u32> {
        if let Some(known) = sdk.protocol_version_info().verified_version {
            return Some(known);
        }
        if self.ready().is_ok() {
            use dash_sdk::platform::fetch_current_no_parameters::FetchCurrent;
            // Failed: still unknown, and the caller says so.
            let _ = dpp::block::extended_epoch_info::ExtendedEpochInfo::fetch_current(sdk).await;
        }
        sdk.protocol_version_info().verified_version
    }

    /// The network's Platform protocol as a proved answer showed it this run;
    /// `None` before any, or with no SDK yet. Nothing is asked.
    pub async fn proven_protocol(&self) -> Option<u32> {
        self.sdk()
            .await
            .ok()?
            .protocol_version_info()
            .verified_version
    }

    /// While the network is not shown at `needs` yet, one look (the SDK's
    /// `network_proven_below`: inside an epoch its hold answers without a query, past it one
    /// proved read), so a feature of `needs` turns on soon after the network moves. Answers the
    /// protocol known after it.
    pub async fn look_for_protocol(&self, needs: u32) -> Option<u32> {
        let sdk = self.sdk().await.ok()?;
        if sdk.protocol_version_info().verified_version < Some(needs) && self.ready().is_ok() {
            // Failed: still what it was; the next round looks again.
            let _ = sdk.network_proven_below(needs).await;
        }
        sdk.protocol_version_info().verified_version
    }

    /// Keeps the picture of a model document just read, to draw by its key: the
    /// renderer otherwise had it only in the run that made the model.
    pub fn keep_workshop_picture(&self, doc: &dpp::document::Document) {
        let Some((key, bytes, deflated)) = crate::platform::workshop_read::model_picture(doc)
        else {
            return;
        };
        let mut kept = self
            .workshop_pictures
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        kept.retain(|p| p.key != key);
        kept.push(WorkshopPicture {
            key,
            bytes: bytes.into(),
            deflated,
        });
        if kept.len() > WORKSHOP_PICTURES {
            kept.remove(0);
        }
    }

    /// A model's picture read this run, by its key: its stored bytes and whether they
    /// are raw deflate.
    pub fn workshop_picture(&self, key: &str) -> Option<(Arc<[u8]>, bool)> {
        self.workshop_pictures
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .find(|p| p.key == key)
            .map(|p| (p.bytes.clone(), p.deflated))
    }

    /// Proofs of Platform data can be checked: our masternode lists, and so the quorum keys,
    /// are in. Asking before that fails, and the SDK would hold it against the node it asked.
    pub fn platform_ready(&self) -> bool {
        self.status().masternodes.is_some_and(|m| m.done)
    }

    /// A read of Platform data may go out: [`Self::platform_ready`], else [`NOT_READY`] without
    /// asking anyone. Before the masternode lists are in, our provider has no quorum key, the
    /// proof fails, and the SDK bans the node it asked and the next ones it retries on — on
    /// every start, 15–20 DAPI nodes. Every proved read here starts with it, so a
    /// caller that forgets [`Self::until_platform_ready`] costs nothing.
    pub fn ready(&self) -> Result<(), String> {
        if !self.platform_ready() {
            return Err(NOT_READY.to_owned());
        }
        #[cfg(any(test, feature = "test-support"))]
        self.proof_reads.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    /// Returns once [`Self::platform_ready`].
    pub async fn until_platform_ready(&self) {
        while !self.platform_ready() {
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        }
    }

    /// Is this DPNS label free (proved)? `label` is already normalized by [`crate::dpns`].
    pub async fn name_available(&self, label: &str) -> Result<bool, String> {
        // (Audit Д9): as every proved read, not before the lists.
        self.ready()?;
        #[cfg(feature = "credit-demo")]
        if self.demo.is_some() {
            return self.resolve_name(label).await.map(|owner| owner.is_none());
        }
        self.sdk()
            .await?
            .is_dpns_name_available(label)
            .await
            .map_err(|e| e.to_string())
    }

    /// The identity that owns this DPNS label (proved), in base58.
    pub async fn resolve_name(&self, label: &str) -> Result<Option<String>, String> {
        self.ready()?;
        #[cfg(feature = "credit-demo")]
        if let Some(demo) = &self.demo {
            return Ok(demo.resolve(label));
        }
        Ok(self
            .sdk()
            .await?
            .resolve_dpns_name(label)
            .await
            .map_err(|e| e.to_string())?
            .map(|id| id.to_string(Encoding::Base58)))
    }

    /// Starts platform-wallet's background sync of Platform address balances (its own thread,
    /// every 30 s). Proofs need the masternode lists: call once [`Self::platform_ready`].
    /// Idempotent.
    pub async fn start_platform_sync(&self) {
        if let Ok(manager) = self.manager().await {
            let sync = manager.platform_address_sync_arc();
            if !sync.is_running() {
                sync.set_interval(std::time::Duration::from_secs(30));
                sync.start();
            }
            // DashPay: contact requests both ways, profiles, payments (every 15 s).
            let dashpay = manager.dashpay_sync_arc();
            if !dashpay.is_running() {
                dashpay.start();
            }
        }
    }

    /// The wallet's next unused Platform address (`tdash1…`) and the credits on all its
    /// Platform addresses, as of the last sync.
    pub async fn platform_address(&self, wallet: &PlatformWallet) -> Result<(String, u64), String> {
        let address = wallet
            .platform()
            .next_unused_receive_address(PlatformPaymentAccountKey {
                account: 0,
                key_class: 0,
            })
            .await
            .map_err(|e| e.to_string())?;
        Ok((
            address.to_bech32m_string(crate::network::dash()),
            wallet.platform().total_credits().await,
        ))
    }

    /// R-4: the collateral outpoints of the wallet's own masternodes, as the masternode
    /// list was last read — every status but Retired (Pending and Unknown too: until the list
    /// reaches a node's registration it is held), the whole set, which replaces the one before.
    pub fn set_collateral_outpoints(
        &self,
        outpoints: std::collections::BTreeSet<key_wallet::dashcore::OutPoint>,
    ) {
        *self
            .collateral_outpoints
            .write()
            .unwrap_or_else(|e| e.into_inner()) = outpoints;
    }

    /// R-4: what a payment leaves alone ([`crate::convert::Collateral`]) — the
    /// collaterals of the wallet's nodes and the coins held for a shared
    /// registration ([`shared_reserve`]).
    pub fn collateral(&self) -> crate::convert::Collateral {
        let collateral = self
            .collateral_outpoints
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        crate::convert::Collateral::new(collateral)
            .with_reserve(self.shared_reserved())
            .with_proposal_reserve(
                self.proposal_reserve
                    .read()
                    .ok()
                    .and_then(|held| held.clone()),
            )
    }

    /// Where a withdrawal to the wallet's own Core balance goes — the next
    /// unused address of the BIP44 account's change chain, not the one «Receive» shows,
    /// reserved until the payout so no other withdrawal and no payment's change takes it
    /// ([`crate::change_reserve`]).
    pub async fn own_change_address(&self, wallet: &PlatformWallet) -> Result<String, String> {
        let mut manager = wallet.wallet_manager().write().await;
        let (held, info) = manager
            .get_wallet_and_info_mut(&wallet.wallet_id())
            .ok_or("The wallet is not open")?;
        let xpub = held
            .accounts
            .standard_bip44_accounts
            .get(&0)
            .map(|a| a.account_xpub)
            .ok_or("No BIP44 account")?;
        crate::change_reserve::reserve(&mut info.core_wallet, xpub, crate::change_reserve::now())
    }

    /// The change addresses of withdrawals still on their way, reserved again
    /// (after a restart, and kept fresh). How many are reserved.
    pub async fn hold_change_addresses(
        &self,
        wallet: &PlatformWallet,
        addresses: &[String],
    ) -> usize {
        let mut manager = wallet.wallet_manager().write().await;
        match manager.get_wallet_and_info_mut(&wallet.wallet_id()) {
            Some((_, info)) => crate::change_reserve::hold(
                &mut info.core_wallet,
                addresses,
                crate::change_reserve::now(),
            ),
            None => 0,
        }
    }

    /// A withdrawal refused for sure gives its change address back.
    pub async fn release_change_address(&self, wallet: &PlatformWallet, address: &str) {
        let mut manager = wallet.wallet_manager().write().await;
        if let Some((_, info)) = manager.get_wallet_and_info_mut(&wallet.wallet_id()) {
            crate::change_reserve::release(&mut info.core_wallet, address);
        }
    }

    /// Sends `credits` from the wallet's first identity (the one the interface shows), signed
    /// with its TRANSFER key, then reads its balance back.
    pub async fn send_credits(
        &self,
        wallet: &PlatformWallet,
        keys: &key_wallet::Wallet,
        me: &Identifier,
        to: CreditPayee,
        credits: u64,
    ) -> Result<(), CreditSendError> {
        let (from, signer) = Self::signing(wallet, keys, me)
            .await
            .map_err(CreditSendError::before_submission)?;
        #[cfg(feature = "credit-demo")]
        if let Some(demo) = &self.demo {
            return demo.submit(wallet, &from, &signer, to, credits).await;
        }
        let id = from.id();
        let identities = wallet.identity();
        match to {
            CreditPayee::Identity(to) => {
                identities
                    .transfer_credits_with_external_signer(&id, &to, credits, &signer, None)
                    .await?
            }
            CreditPayee::Platform(address) => identities
                .transfer_credits_to_addresses_with_external_signer(
                    &id,
                    BTreeMap::from([(address, credits)]),
                    &signer,
                    None,
                )
                .await
                .map(|_| ())?,
            CreditPayee::Core(address) => {
                identities
                    .withdraw_credits_with_external_signer(&id, credits, &address, &signer, None)
                    .await?
            }
        }
        let _ = identities.refresh_identity(&id).await;
        Ok(())
    }

    pub async fn wallet(&self, id: &WalletId) -> Option<Arc<PlatformWallet>> {
        self.manager().await.ok()?.get_wallet(id).await
    }

    /// The payment to `to`, built and signed, not sent. With `chosen` only those
    /// coins are candidates — largest first, or with `all` every one of them and no change — and
    /// the signed transaction is checked against them before anything is sent (R-6, АРХ-2).
    #[cfg(test)]
    async fn funded_payment(
        &self,
        wallet: &PlatformWallet,
        keys: &key_wallet::Wallet,
        to: &Address,
        amount: u64,
        chosen: Option<&evolite_api::CoinChoice>,
        fee_rate: Option<u64>,
    ) -> Result<platform_wallet::SignedCoreTransaction, String> {
        let one = [Recipient {
            to: to.clone(),
            amount,
            // «Max» of chosen coins: at least `amount`, as before.
            all: chosen.is_some_and(|c| c.all()),
        }];
        self.funded_many(wallet, keys, &one, chosen, fee_rate).await
    }

    /// The payment to `recipients`, one transaction, built and signed, not sent. Checked
    /// before anything is sent (А-1, А-2): it pays each recipient as asked
    /// ([`pays_as_asked`]), takes only the chosen coins, and is not larger than the
    /// network relays ([`MAX_SIGNED_SIZE`]); else abandoned, its coins back at once.
    async fn funded_many(
        &self,
        wallet: &PlatformWallet,
        keys: &key_wallet::Wallet,
        recipients: &[Recipient],
        chosen: Option<&evolite_api::CoinChoice>,
        fee_rate: Option<u64>,
    ) -> Result<platform_wallet::SignedCoreTransaction, String> {
        self.fund_with_collateral(
            wallet,
            keys,
            recipients,
            chosen,
            fee_rate,
            self.collateral(),
        )
        .await
    }

    // Either kind of input may have been reserved since the preview. Require the
    // complete choice to remain available before handing it to the signer.
    fn selected_inputs(
        mut ordinary: Vec<key_wallet::Utxo>,
        mut unfinished: Vec<key_wallet::Utxo>,
        choice: &evolite_api::CoinChoice,
    ) -> Result<(Vec<key_wallet::Utxo>, bool), String> {
        ordinary.retain(|coin| !coin.is_locked);
        unfinished.retain(|coin| !coin.is_locked);
        crate::coins::within_apart(ordinary, unfinished, choice.outpoints())
            .map_err(|e| crate::coins::refusal(&e))
    }

    async fn fund_with_collateral(
        &self,
        wallet: &PlatformWallet,
        keys: &key_wallet::Wallet,
        recipients: &[Recipient],
        chosen: Option<&evolite_api::CoinChoice>,
        fee_rate: Option<u64>,
        collateral: crate::convert::Collateral,
    ) -> Result<platform_wallet::SignedCoreTransaction, String> {
        use key_wallet::wallet::managed_wallet_info::coin_selection::SelectionStrategy;
        // The candidates are ours to give, and the accounts only keep the books (`true`): left to
        // itself the builder takes any coin marked locked, verified or not.
        let collateral = crate::convert::collateral_for(collateral, chosen);
        let coins = crate::convert::payable_coins(
            &wallet.state().await.core_wallet,
            |txid| self.instant_lock_verified(txid),
            &collateral,
        );
        // Coins of the mixing account not fully mixed go only alone, chosen by hand (
        // AC-A6); then that account signs them too, and the change goes to the first source.
        let mut sources = SEND_FUNDING_SOURCES.to_vec();
        let sets = match chosen {
            None => vec![coins],
            Some(choice) => {
                let unfinished: Vec<_> = {
                    let state = wallet.state().await;
                    let stored = self.stored_history();
                    crate::convert::unfinished_coins(&state.core_wallet, &stored, |txid| {
                        self.instant_lock_verified(txid)
                    })
                    .into_iter()
                    .map(|(u, _)| u)
                    .filter(|u| {
                        !collateral.guards(u)
                            && crate::convert::coin_is_final(
                                u,
                                |txid: &key_wallet::dashcore::Txid| {
                                    self.instant_lock_verified(txid)
                                },
                            )
                    })
                    .collect()
                };
                let (coins, mixing) = Self::selected_inputs(coins, unfinished, choice)?;
                if mixing {
                    sources.push(
                        key_wallet::wallet::managed_wallet_info::transaction_building::AccountTypePreference::CoinJoin,
                    );
                }
                // A collateral taken on purpose pays only when the other chosen coins do not.
                crate::convert::sets_to_try(coins, &collateral, choice.all())
            }
        };
        let strategy = chosen.map(|choice| {
            if choice.all() {
                SelectionStrategy::All
            } else {
                SelectionStrategy::LargestFirst
            }
        });
        let mut built = Err(String::new());
        for set in sets {
            let builder = multi_payment_builder(recipients, fee_rate).add_inputs(set);
            let builder = match strategy {
                Some(strategy) => builder.set_selection_strategy(strategy),
                None => builder,
            };
            #[cfg(test)]
            assert!(!self.forbid_payment, "unexpected payment signing");
            // A set that does not cover the payment reserves nothing: the next one is tried.
            match wallet
                .core()
                .finalize_transaction_with_options(builder, &sources, 0, keys, true)
                .await
            {
                Ok(signed) => {
                    built = Ok(signed);
                    break;
                }
                Err(error) if insufficient_core_funds(&error) => built = Err(error.to_string()),
                Err(error) => return Err(error.to_string()),
            }
        }
        let signed = built?;
        let tx = signed.transaction();
        let refused = if key_wallet::dashcore::consensus::encode::serialize(tx).len()
            > MAX_SIGNED_SIZE
        {
            Some(too_large_text().to_owned())
        } else {
            let own = {
                use key_wallet::wallet::managed_wallet_info::wallet_info_interface::WalletInfoInterface;
                wallet.state().await.core_wallet.monitored_addresses()
            };
            let outputs: Vec<_> = tx
                .output
                .iter()
                .map(|o| (o.script_pubkey.clone(), o.value))
                .collect();
            // «Max»: an «All» row is the set less the fee shown; less than that is a higher fee.
            let inputs: Vec<_> = tx.input.iter().map(|i| i.previous_output).collect();
            let kept = chosen.is_none_or(|choice| {
                crate::coins::inputs_kept(&inputs, choice.outpoints(), choice.all())
            }) && pays_as_asked(&outputs, recipients, |script| {
                Address::from_script(script, crate::network::dash()).is_ok_and(|a| own.contains(&a))
            });
            (!kept).then(|| crate::coins::refusal(&crate::coins::ChoiceError::Changed))
        };
        if let Some(refusal) = refused {
            // Not sent: the coins it reserved go back at once.
            wallet.core().abandon_transaction(&signed).await;
            return Err(refusal);
        }
        Ok(signed)
    }

    /// Builds, signs (with `keys`) and broadcasts a payment to `to`, of final coins only
    /// ([`crate::convert::payable_coins`]). The choice among them and the reservation of the spent
    /// coins are platform-wallet's; a payment with no clear answer is
    /// reported, never resent.
    pub async fn pay(
        &self,
        wallet: &PlatformWallet,
        keys: &key_wallet::Wallet,
        to: &Address,
        amount: u64,
        chosen: Option<&evolite_api::CoinChoice>,
        fees: (Option<u64>, Option<u64>),
    ) -> Result<Paid, String> {
        let one = [Recipient {
            to: to.clone(),
            amount,
            all: chosen.is_some_and(|c| c.all()),
        }];
        self.pay_many(wallet, keys, &one, chosen, fees).await
    }

    /// [`Self::pay`] to several recipients, one transaction. `sent` is what all of
    /// them get together («To recipients»).
    pub async fn pay_many(
        &self,
        wallet: &PlatformWallet,
        keys: &key_wallet::Wallet,
        recipients: &[Recipient],
        chosen: Option<&evolite_api::CoinChoice>,
        (fee_rate, fee_shown): (Option<u64>, Option<u64>),
    ) -> Result<Paid, String> {
        let _spending = self.proposal_spend.read().await;
        let signed = self
            .funded_many(wallet, keys, recipients, chosen, fee_rate)
            .await?;
        self.relay_payment(wallet, recipients, signed, fee_shown)
            .await
    }

    async fn relay_payment(
        &self,
        wallet: &PlatformWallet,
        recipients: &[Recipient],
        signed: platform_wallet::SignedCoreTransaction,
        fee_shown: Option<u64>,
    ) -> Result<Paid, String> {
        #[cfg(test)]
        assert!(!self.forbid_payment, "unexpected payment relay");
        // R-7 (AC-T-F4): the coins moved since the last look and the fee grew past
        // what it showed — not sent, the coins it reserved back at once.
        if fee_grew(signed.fee(), fee_shown) {
            wallet.core().abandon_transaction(&signed).await;
            return Err(fee_changed_text().to_owned());
        }
        let fee = signed.fee();
        let txid = signed.transaction().txid().to_string();
        let sent = paid_to_all(signed.transaction(), recipients);
        // On 5.1: our own send is never expired as a peer's frozen spend.
        self.mark_own(signed.transaction().txid());
        match wallet.core().broadcast_finalized_transaction(&signed).await {
            Ok(_) => Ok(Paid {
                txid,
                fee,
                sent,
                relayed: true,
            }),
            Err(platform_wallet::PlatformWalletError::TransactionBroadcastUnconfirmed(_)) => {
                Ok(Paid {
                    txid,
                    fee,
                    sent,
                    relayed: false,
                })
            }
            Err(e) => Err(e.to_string()),
        }
    }

    /// Builds, signs (with `keys`) and broadcasts a payment of exactly `amount` to `to` from the
    /// mixed coins of `plan` (phase A): the CoinJoin account alone, its other coins not
    /// offered (`reservation_only`), at the fee rate that burns the excess
    /// ([`crate::mixed_pay::burning_rate`]). The CoinJoin account has no change address, so
    /// the builder cannot give change there. The signed transaction is checked
    /// ([`crate::mixed_pay::check_signed`]) and abandoned, not sent, if it is not exactly that.
    pub async fn pay_mixed(
        &self,
        wallet: &PlatformWallet,
        keys: &key_wallet::Wallet,
        to: &Address,
        amount: u64,
        plan: &crate::mixed_pay::MixedPlan,
    ) -> Result<Paid, String> {
        use key_wallet::wallet::managed_wallet_info::transaction_building::AccountTypePreference;
        let collateral = self.collateral();
        if plan.coins.iter().any(|coin| collateral.guards(coin)) {
            return Err("The selected coins are reserved".into());
        }
        let rate = crate::mixed_pay::burning_rate(to, amount, plan)?;
        let builder = crate::mixed_pay::mixed_builder(to, amount, &plan.coins, rate);
        let signed = wallet
            .core()
            .finalize_transaction_with_options(
                builder,
                &[AccountTypePreference::CoinJoin],
                0,
                keys,
                true,
            )
            .await
            .map_err(|e| e.to_string())?;
        if let Err(why) = crate::mixed_pay::check_signed(signed.transaction(), to, amount, plan) {
            // Not sent: the coins it reserved go back at once.
            wallet.core().abandon_transaction(&signed).await;
            return Err(why);
        }
        let fee = signed.fee();
        let txid = signed.transaction().txid().to_string();
        // On 5.1: our own send is never expired as a peer's frozen spend.
        self.mark_own(signed.transaction().txid());
        match wallet.core().broadcast_finalized_transaction(&signed).await {
            Ok(_) => Ok(Paid {
                txid,
                fee,
                sent: amount,
                relayed: true,
            }),
            Err(platform_wallet::PlatformWalletError::TransactionBroadcastUnconfirmed(_)) => {
                Ok(Paid {
                    txid,
                    fee,
                    sent: amount,
                    relayed: false,
                })
            }
            Err(e) => Err(e.to_string()),
        }
    }

    /// Stops the SPV client and the sync workers; the store and the SPV data stay for the next
    /// start.
    pub async fn stop(&self) {
        let _one = self.starting.lock().await;
        #[cfg(any(test, feature = "test-support"))]
        self.stops.fetch_add(1, Ordering::Relaxed);
        let manager = self.manager.lock().await.take();
        *self.client.lock().unwrap_or_else(|e| e.into_inner()) = None;
        self.store_open.store(false, Ordering::Relaxed);
        if let Some(manager) = manager {
            let store = self.let_persister_go();
            tear_down(&manager).await;
            close(store);
        }
    }

    /// Our handle on the store goes with the manager's (`save_pools`): one kept would
    /// hold the file open, and the next open of it would be refused (one persister per file).
    /// Given back so the caller closes it once the manager is torn down ([`close`]).
    fn let_persister_go(&self) -> Option<Arc<crate::store::Store<SqlitePersister>>> {
        self.persister
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
    }
}

/// 5.1: the store's file is closed once its manager is torn down, whoever in platform-wallet
/// still holds a handle on the store (one did after every stop, and the next open of the file
/// in this process — a test's restart, lock → unlock, another wallet — was refused «already
/// open»). Closed after the teardown, so the teardown's own writes still land.
fn close(store: Option<Arc<crate::store::Store<SqlitePersister>>>) {
    if let Some(store) = store {
        drop(store.close());
    }
}

/// Only the SDK can initialize the synchronous mirror. Check it while
/// the loaded manager is still private and no SPV events can intervene.
async fn verify_loaded_balances(manager: &Manager) -> Result<(), String> {
    use key_wallet::wallet::managed_wallet_info::wallet_info_interface::WalletInfoInterface;

    for id in manager.wallet_ids().await {
        let wallet = manager
            .get_wallet(&id)
            .await
            .ok_or_else(|| "Missing restored wallet".to_owned())?;
        let state = wallet.state().await;
        let inner = state.core_wallet.balance();
        let mirror = wallet.balance();
        if mirror.confirmed() != inner.confirmed()
            || mirror.unconfirmed() != inner.unconfirmed()
            || mirror.immature() != inner.immature()
            || mirror.locked() != inner.locked()
        {
            return Err("Inconsistent restored wallet balance".to_owned());
        }
    }
    Ok(())
}

/// Lets a manager go with everything it holds: its SPV client and sync workers, then its
/// wallets, so its store is closed when the last handle drops.
async fn tear_down(manager: &Manager) {
    // Everything first, in order: SPV, then the sync workers (Platform addresses, DashPay)
    // that block on this runtime and would panic if it went away under them. Their passes
    // are sealed then: none reads a wallet while it is removed below (R-29: a pass running
    // during the removal panicked "wallet exists in guard").
    let _ = manager.shutdown().await;
    // Then the wallets: the sync workers share the manager's map of them and outlive the
    // manager, and a wallet in it keeps the store open — a deleted wallet's files stayed held
    // until the app quit.
    for id in manager.wallet_ids().await {
        let _ = manager.remove_wallet(&id).await;
    }
}

/// What `tx` pays to the recipients' scripts together (a script twice counted once).
fn paid_to_all(tx: &key_wallet::dashcore::Transaction, recipients: &[Recipient]) -> u64 {
    let mut scripts: Vec<_> = recipients.iter().map(|r| r.to.script_pubkey()).collect();
    scripts.dedup();
    scripts.sort();
    scripts.dedup();
    tx.output
        .iter()
        .filter(|o| scripts.contains(&o.script_pubkey))
        .map(|o| o.value)
        .sum()
}

/// key-wallet's id of the wallet a seed makes (from its root public key; not secret).
/// R-12: by the seed, so one phrase with two passphrases is two wallets.
pub fn wallet_id_of(seed: &[u8; 64]) -> Result<WalletId, String> {
    crate::keys_from(seed)
        .map(|wallet| wallet.compute_wallet_id())
        .map_err(|_| "the phrase does not make a wallet".to_owned())
}

/// The SPV client's configuration: `network`, its store at `storage`, and either `own_node`
/// alone (R-14: never DNS seeds instead) or [`CORE_PEERS`] peers found by the client. Since 5.1
/// dash-spv picks them as it likes, with no limit per subnet: evolite's `peers` patch was not
/// carried to v0.46.1 (No. 8, `vendor/rust-dashcore/EVOLITE.md`).
pub(crate) fn client_config(
    network: key_wallet::Network,
    storage: std::path::PathBuf,
    own_node: Option<std::net::SocketAddr>,
) -> ClientConfig {
    let mut config = ClientConfig::new(network)
        .with_storage_path(storage)
        .with_user_agent(format!("/evolite:{}/", env!("CARGO_PKG_VERSION")));
    // SPV item 2b: eight peers, not dash-spv's three, so that a few slow or lying ones
    // neither stall nor eclipse us.
    config.max_peers = CORE_PEERS;
    if let Some(addr) = own_node {
        config.add_peer(addr);
        config = config.with_restrict_to_configured_peers(true);
    }
    config
}

/// How many Core peers the SPV client keeps (SPV item 2b).
pub const CORE_PEERS: u32 = 8;

#[cfg(test)]
mod query_index_tests;
fn insufficient_core_funds(error: &platform_wallet::PlatformWalletError) -> bool {
    use platform_wallet::PlatformWalletError;
    matches!(
        error,
        PlatformWalletError::CoreInsufficientFunds { .. }
            | PlatformWalletError::CorePooledInsufficientFunds { .. }
    )
}

#[cfg(test)]
mod tests;

//! Verified ProRegTx claims for every entry of the checked masternode list.
//!
//! The SML summary commits to a ProRegTx hash but omits the collateral outpoint. This module
//! recovers the public registration transaction from the wallet's history, a local cache beside
//! the store, or DAPI Core `getTransaction`, and accepts it only when the txid, payload and
//! internal collateral match the checked list entry.

use super::{Chain, Manager};
use key_wallet::dashcore::blockdata::transaction::special_transaction::provider_registration::{
    ProviderMasternodeType, ProviderRegistrationPayload,
};
use key_wallet::dashcore::consensus::deserialize;
use key_wallet::dashcore::consensus::encode::serialize_hex;
use key_wallet::dashcore::transaction::TransactionPayload;
use key_wallet::dashcore::{OutPoint, Transaction, Txid};
use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const CLAIM_RESPONSE_BYTES: usize = 128 * 1024;
const FETCH_TIMEOUT: Duration = Duration::from_secs(10);
const FETCH_RETRIES: usize = 2;
const FETCH_CONCURRENCY: usize = 8;
const CACHE_BATCH: usize = 64;
const SESSION_REQUEST_LIMIT: usize = 4000;
const MISS_LIMIT_PER_ENTRY: u8 = 3;

#[derive(Clone, Debug)]
pub(super) struct VerifiedClaim {
    pub(super) outpoint: OutPoint,
    pub(super) payload: ProviderRegistrationPayload,
}

struct CachedClaim {
    tx: Transaction,
    claim: VerifiedClaim,
}

#[derive(Default)]
struct State {
    entries: BTreeMap<[u8; 32], CachedClaim>,
    misses: BTreeMap<[u8; 32], u8>,
    requests: usize,
}

pub(super) struct RegistrationClaims {
    path: Mutex<Option<PathBuf>>,
    state: Mutex<State>,
    loader_started: AtomicBool,
}

impl Default for RegistrationClaims {
    fn default() -> Self {
        Self {
            path: Mutex::new(None),
            state: Mutex::new(State::default()),
            loader_started: AtomicBool::new(false),
        }
    }
}

/// Verify that `tx` is the ProRegTx committed to by `expected` and derive its collateral.
pub(super) fn verify_claim(expected: [u8; 32], tx: &Transaction) -> Result<VerifiedClaim, ()> {
    use key_wallet::dashcore::consensus::Encodable;

    let Some(TransactionPayload::ProviderRegistrationPayloadType(payload)) =
        &tx.special_transaction_payload
    else {
        return Err(());
    };
    // A stored record is decoded by serde; only a payload that encodes as Core's wire format
    // counts as a registration. Checked before txid(), which assumes the same encoding.
    payload
        .consensus_encode(&mut std::io::sink())
        .map_err(|_| ())?;
    if tx.txid().to_byte_array() != expected {
        return Err(());
    }
    if payload.masternode_mode != 0 || payload.operator_reward > 10_000 {
        return Err(());
    }
    let mut outpoint = payload.collateral_outpoint;
    if outpoint.txid == Txid::all_zeros() {
        let amount = match payload.masternode_type {
            ProviderMasternodeType::Regular => {
                crate::registration::collateral_amount(evolite_api::MasternodeKind::Regular)
            }
            ProviderMasternodeType::HighPerformance => {
                crate::registration::collateral_amount(evolite_api::MasternodeKind::Evonode)
            }
        };
        let output = tx.output.get(outpoint.vout as usize).ok_or(())?;
        if output.value != amount {
            return Err(());
        }
        outpoint.txid = tx.txid();
    }
    Ok(VerifiedClaim {
        outpoint,
        payload: payload.clone(),
    })
}

fn key_hex(hash: &[u8; 32]) -> String {
    hash.iter().map(|b| format!("{b:02x}")).collect()
}

fn hash_from_hex(text: &str) -> Option<[u8; 32]> {
    if text.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (index, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(text.get(index * 2..index * 2 + 2)?, 16).ok()?;
    }
    Some(out)
}

impl RegistrationClaims {
    /// Load the verified cache beside the store. Entries that no longer verify are dropped and
    /// the pruned file is written back.
    pub(super) fn set_path(&self, path: PathBuf) {
        *self.path.lock().unwrap_or_else(|e| e.into_inner()) = Some(path.clone());
        // An unread cache is empty; read_cache sets the bad file aside.
        let saved: BTreeMap<String, String> =
            crate::json_file::read_cache(&path, |bytes| serde_json::from_slice(bytes).ok())
                .unwrap_or_else(BTreeMap::new);
        let mut loaded = BTreeMap::new();
        for (key, tx_hex) in &saved {
            let Some(hash) = hash_from_hex(key) else {
                continue;
            };
            let Some(bytes) = decode_hex(tx_hex) else {
                continue;
            };
            let Ok(tx) = deserialize::<Transaction>(&bytes) else {
                continue;
            };
            if let Ok(claim) = verify_claim(hash, &tx) {
                loaded.insert(hash, CachedClaim { tx, claim });
            }
        }
        let changed = loaded.len() != saved.len();
        self.state.lock().unwrap_or_else(|e| e.into_inner()).entries = loaded;
        if changed {
            self.save();
        }
    }

    pub(super) fn claim(&self, hash: [u8; 32]) -> Option<VerifiedClaim> {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entries
            .get(&hash)
            .map(|cached| cached.claim.clone())
    }

    fn insert(&self, hash: [u8; 32], tx: Transaction, claim: VerifiedClaim) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.entries.insert(hash, CachedClaim { tx, claim });
        state.misses.remove(&hash);
    }

    /// Drop entries for SML hashes that are gone and write the cache when it changed.
    pub(super) fn retain(&self, sml: &BTreeSet<[u8; 32]>) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let before = state.entries.len();
        state.entries.retain(|hash, _| sml.contains(hash));
        state.misses.retain(|hash, _| sml.contains(hash));
        let changed = state.entries.len() != before;
        drop(state);
        if changed {
            self.save();
        }
    }

    fn save(&self) {
        let path = self.path.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let Some(path) = path else {
            return;
        };
        let saved: BTreeMap<String, String> = self
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entries
            .iter()
            .map(|(hash, cached)| (key_hex(hash), serialize_hex(&cached.tx)))
            .collect();
        let _ = crate::json_file::save(&path, &saved);
    }

    pub(super) fn missing(&self, hashes: &BTreeSet<[u8; 32]>) -> Vec<[u8; 32]> {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        hashes
            .iter()
            .copied()
            .filter(|hash| !state.entries.contains_key(hash))
            .collect()
    }

    /// Whether this session may still ask DAPI for `hash`.
    pub(super) fn can_attempt(&self, hash: [u8; 32]) -> bool {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.requests < SESSION_REQUEST_LIMIT
            && state
                .misses
                .get(&hash)
                .copied()
                .is_none_or(|misses| misses < MISS_LIMIT_PER_ENTRY)
    }

    fn start_attempt(&self, hash: [u8; 32]) -> bool {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.requests >= SESSION_REQUEST_LIMIT
            || state
                .misses
                .get(&hash)
                .copied()
                .is_some_and(|misses| misses >= MISS_LIMIT_PER_ENTRY)
        {
            return false;
        }
        state.requests += 1;
        true
    }

    fn record_miss(&self, hash: [u8; 32]) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let misses = state.misses.entry(hash).or_default();
        *misses = misses.saturating_add(1);
    }

    #[cfg(test)]
    fn session_requests(&self) -> usize {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .requests
    }
}

fn decode_hex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) {
        return None;
    }
    let mut out = Vec::with_capacity(text.len() / 2);
    for index in (0..text.len()).step_by(2) {
        out.push(u8::from_str_radix(text.get(index..index + 2)?, 16).ok()?);
    }
    Some(out)
}

fn claim_request_settings() -> dash_sdk::RequestSettings {
    dash_sdk::RequestSettings {
        timeout: Some(FETCH_TIMEOUT),
        retries: Some(FETCH_RETRIES),
        ban_failed_address: Some(true),
        max_decoding_message_size: Some(CLAIM_RESPONSE_BYTES),
        ..Default::default()
    }
}

async fn fetch_from_dapi(sdk: Arc<dash_sdk::Sdk>, hash: [u8; 32]) -> Result<Transaction, ()> {
    let txid = Txid::from_byte_array(hash);
    let fetched = sdk
        .get_transaction_placement(&txid.to_string(), claim_request_settings())
        .await
        .map_err(|_| ())?
        .ok_or(())?;
    Ok(fetched.transaction)
}

#[derive(Default, Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct FetchResult {
    pub(super) verified: usize,
    pub(super) failed: usize,
}

/// Fetch unresolved SML entries in batches, at most eight at a time, saving the cache after
/// each batch. Every entry has its own miss limit and the session shares one request budget.
async fn fetch_claims<F, Fut>(
    claims: Arc<RegistrationClaims>,
    hashes: Vec<[u8; 32]>,
    fetch: Arc<F>,
) -> FetchResult
where
    F: Fn([u8; 32]) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<Transaction, ()>> + Send + 'static,
{
    let mut result = FetchResult::default();
    for chunk in hashes.chunks(CACHE_BATCH) {
        let mut tasks = tokio::task::JoinSet::new();
        let mut next = 0;
        while next < chunk.len() || !tasks.is_empty() {
            while tasks.len() < FETCH_CONCURRENCY && next < chunk.len() {
                let hash = chunk[next];
                next += 1;
                if !claims.start_attempt(hash) {
                    continue;
                }
                let fetch = fetch.clone();
                tasks.spawn(async move { (hash, fetch(hash).await) });
            }
            let Some(joined) = tasks.join_next().await else {
                break;
            };
            let Ok((hash, outcome)) = joined else {
                continue;
            };
            match outcome.and_then(|tx| {
                let claim = verify_claim(hash, &tx)?;
                Ok((tx, claim))
            }) {
                Ok((tx, claim)) => {
                    claims.insert(hash, tx, claim);
                    result.verified += 1;
                }
                Err(()) => {
                    claims.record_miss(hash);
                    result.failed += 1;
                }
            }
        }
        claims.save();
    }
    result
}

struct LoaderGuard(Arc<RegistrationClaims>);

impl Drop for LoaderGuard {
    fn drop(&mut self) {
        self.0.loader_started.store(false, Ordering::SeqCst);
    }
}

/// Releases the start latch if setting up the task is cancelled or fails before spawn.
struct StartGuard<'a> {
    latch: &'a AtomicBool,
    armed: bool,
}

impl<'a> StartGuard<'a> {
    fn new(latch: &'a AtomicBool) -> Self {
        Self {
            latch,
            armed: false,
        }
    }

    fn arm(&mut self) {
        self.armed = true;
    }
}

impl Drop for StartGuard<'_> {
    fn drop(&mut self) {
        if !self.armed {
            self.latch.store(false, Ordering::SeqCst);
        }
    }
}

async fn run_loader(
    claims: Arc<RegistrationClaims>,
    manager: Arc<Manager>,
    sdk: Arc<dash_sdk::Sdk>,
) {
    let _guard = LoaderGuard(claims.clone());
    let mut backoff = Duration::from_secs(1);
    loop {
        let Some(list) = manager.spv().masternode_list_summaries().await else {
            return;
        };
        let sml: BTreeSet<[u8; 32]> = list.iter().map(|node| node.pro_tx_hash).collect();
        claims.retain(&sml);
        let missing = claims.missing(&sml);
        if missing.is_empty() || !missing.iter().any(|hash| claims.can_attempt(*hash)) {
            return;
        }
        let fetch = {
            let sdk = sdk.clone();
            Arc::new(move |hash: [u8; 32]| {
                let sdk = sdk.clone();
                async move { fetch_from_dapi(sdk, hash).await }
            })
        };
        let result = fetch_claims(claims.clone(), missing, fetch).await;
        if claims.missing(&sml).is_empty() {
            return;
        }
        if result.failed == 0 && result.verified == 0 {
            return;
        }
        if result.verified > 0 {
            backoff = Duration::from_secs(1);
        }
        tokio::time::sleep(backoff).await;
        backoff = (backoff * 2).min(Duration::from_secs(60));
    }
}

impl Chain {
    pub(super) fn set_registration_claims_path(&self, path: PathBuf) {
        self.registration_claims.set_path(path);
    }

    /// Start the one background warm-up task for the checked list on testnet, once the list is
    /// at the header tip. Safe to call from list reads and candidate requests.
    pub(super) async fn start_registration_claims(&self) {
        if crate::network::dash() != key_wallet::Network::Testnet {
            return;
        }
        let sync = self.status();
        let Some(tip) = sync.headers.map(|headers| headers.height) else {
            return;
        };
        if !sync
            .masternodes
            .is_some_and(|list| list.done && list.height == tip)
        {
            return;
        }
        if self
            .registration_claims
            .loader_started
            .swap(true, Ordering::SeqCst)
        {
            return;
        }
        let mut guard = StartGuard::new(&self.registration_claims.loader_started);
        let Ok(manager) = self.manager().await else {
            return;
        };
        let sdk = manager.sdk_arc();
        let claims = self.registration_claims.clone();
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(run_loader(claims, manager, sdk));
            guard.arm();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn registration_vector() -> Transaction {
        let hex = include_str!("vectors/pro_reg_tx_v3_one_payout.hex").trim();
        let bytes = decode_hex(hex).expect("hex");
        deserialize(&bytes).expect("a transaction")
    }

    fn hash_of(tx: &Transaction) -> [u8; 32] {
        tx.txid().to_byte_array()
    }

    fn temp_path(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "evolite-registration-claims-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        dir.join("registration-claims.json")
    }

    #[test]
    fn verify_claim_requires_the_committed_txid_and_a_valid_payload() {
        let tx = registration_vector();
        let hash = hash_of(&tx);
        let claim = verify_claim(hash, &tx).expect("valid vector");
        assert_eq!(claim.outpoint.txid, tx.txid());
        assert_eq!(claim.outpoint.vout, 0);

        let mut wrong = [0u8; 32];
        wrong[0] = 1;
        assert!(verify_claim(wrong, &tx).is_err());

        let mut plain = tx.clone();
        plain.special_transaction_payload = None;
        assert!(verify_claim(hash_of(&plain), &plain).is_err());

        let mut incomplete = tx.clone();
        let Some(TransactionPayload::ProviderRegistrationPayloadType(payload)) =
            &mut incomplete.special_transaction_payload
        else {
            panic!("expected a registration");
        };
        payload.shared_collateral = None;
        assert!(verify_claim(hash, &incomplete).is_err());

        let mut wrong_amount = tx.clone();
        wrong_amount.output[0].value -= 1;
        assert!(verify_claim(hash_of(&wrong_amount), &wrong_amount).is_err());
    }

    #[test]
    fn verify_claim_accepts_an_external_collateral_outpoint() {
        let mut tx = registration_vector();
        let external = OutPoint {
            txid: Txid::from_byte_array([23; 32]),
            vout: 1,
        };
        let Some(TransactionPayload::ProviderRegistrationPayloadType(payload)) =
            &mut tx.special_transaction_payload
        else {
            panic!("expected a registration");
        };
        payload.collateral_outpoint = external;
        let claim = verify_claim(hash_of(&tx), &tx).expect("external collateral");
        assert_eq!(claim.outpoint, external);
    }

    #[test]
    fn verify_claim_rejects_internal_collateral_not_matching_the_kind() {
        let mut tx = registration_vector();
        let Some(TransactionPayload::ProviderRegistrationPayloadType(payload)) =
            &mut tx.special_transaction_payload
        else {
            panic!("expected a registration");
        };
        payload.masternode_type = ProviderMasternodeType::HighPerformance;
        assert!(verify_claim(hash_of(&tx), &tx).is_err());
        tx.output[0].value =
            crate::registration::collateral_amount(evolite_api::MasternodeKind::Evonode);
        assert!(verify_claim(hash_of(&tx), &tx).is_ok());
    }

    #[test]
    fn verify_claim_rejects_an_invalid_mode_or_operator_reward() {
        let mut wrong_mode = registration_vector();
        let Some(TransactionPayload::ProviderRegistrationPayloadType(payload)) =
            &mut wrong_mode.special_transaction_payload
        else {
            panic!("expected a registration");
        };
        payload.masternode_mode = 1;
        assert!(verify_claim(hash_of(&wrong_mode), &wrong_mode).is_err());

        let mut wrong_reward = registration_vector();
        let Some(TransactionPayload::ProviderRegistrationPayloadType(payload)) =
            &mut wrong_reward.special_transaction_payload
        else {
            panic!("expected a registration");
        };
        payload.operator_reward = 10_001;
        assert!(verify_claim(hash_of(&wrong_reward), &wrong_reward).is_err());
    }

    #[test]
    fn loader_start_guard_releases_the_latch_when_not_armed() {
        let claims = RegistrationClaims::default();
        assert!(!claims.loader_started.swap(true, Ordering::SeqCst));
        {
            let _guard = StartGuard::new(&claims.loader_started);
        }
        assert!(!claims.loader_started.load(Ordering::SeqCst));
        assert!(!claims.loader_started.swap(true, Ordering::SeqCst));
        {
            let mut guard = StartGuard::new(&claims.loader_started);
            guard.arm();
        }
        assert!(claims.loader_started.load(Ordering::SeqCst));
    }

    #[test]
    fn cache_keeps_verified_claims_prunes_broken_and_missing_entries() {
        let path = temp_path("cache");
        let tx = registration_vector();
        let hash = hash_of(&tx);
        let claims = RegistrationClaims::default();
        claims.set_path(path.clone());
        claims.insert(hash, tx.clone(), verify_claim(hash, &tx).expect("claim"));
        claims.save();

        // A broken entry is dropped on read and the file pruned.
        let mut saved: BTreeMap<String, String> =
            crate::json_file::read_cache(&path, |b| serde_json::from_slice(b).ok()).expect("saved");
        saved.insert(key_hex(&[9; 32]), "00".into());
        crate::json_file::save(&path, &saved).expect("write");
        let again = RegistrationClaims::default();
        again.set_path(path.clone());
        assert!(again.claim(hash).is_some());
        assert!(again.claim([9; 32]).is_none());

        // Entries gone from the SML are removed and the cache stays public data only.
        again.retain(&BTreeSet::new());
        assert!(again.claim(hash).is_none());
        let saved: BTreeMap<String, String> =
            crate::json_file::read_cache(&path, |b| serde_json::from_slice(b).ok()).expect("saved");
        assert!(saved.is_empty());
        let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
    }

    #[test]
    fn session_request_budget_stops_further_dapi_requests() {
        let path = temp_path("budget");
        let claims = RegistrationClaims::default();
        claims.set_path(path.clone());
        assert!(claims.can_attempt([1; 32]));
        claims
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .requests = SESSION_REQUEST_LIMIT;
        assert!(!claims.can_attempt([1; 32]));
        assert!(!claims.start_attempt([1; 32]));
        let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
    }

    #[test]
    fn unresolved_claims_are_resolving_until_attempts_are_exhausted() {
        let claims = RegistrationClaims::default();
        let first = [9u8; 32];
        let second = [10u8; 32];
        let mut missing = BTreeSet::from([first, second]);
        assert_eq!(
            super::super::registration::unresolved_error(&claims, &missing),
            crate::registration::CollateralLookupError::Resolving
        );
        for _ in 0..MISS_LIMIT_PER_ENTRY {
            claims.record_miss(first);
        }
        assert_eq!(
            super::super::registration::unresolved_error(&claims, &missing),
            crate::registration::CollateralLookupError::Resolving
        );
        for _ in 0..MISS_LIMIT_PER_ENTRY {
            claims.record_miss(second);
        }
        assert_eq!(
            super::super::registration::unresolved_error(&claims, &missing),
            crate::registration::CollateralLookupError::IncompleteHistory
        );
        claims
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .requests = SESSION_REQUEST_LIMIT;
        missing.clear();
        missing.insert([11u8; 32]);
        assert_eq!(
            super::super::registration::unresolved_error(&claims, &missing),
            crate::registration::CollateralLookupError::IncompleteHistory
        );
    }

    #[tokio::test]
    async fn fetch_claims_processes_more_than_one_batch() {
        let path = temp_path("batches");
        let claims = Arc::new(RegistrationClaims::default());
        claims.set_path(path.clone());
        let hashes: Vec<[u8; 32]> = (0..=CACHE_BATCH as u8)
            .map(|index| {
                let mut hash = [0u8; 32];
                hash[0] = index;
                hash
            })
            .collect();
        let fetch = Arc::new(|_hash: [u8; 32]| async move { Err::<Transaction, ()>(()) });
        let result = fetch_claims(claims.clone(), hashes, fetch).await;
        assert_eq!(result.failed, CACHE_BATCH + 1);
        assert_eq!(claims.session_requests(), CACHE_BATCH + 1);
        let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
    }

    #[tokio::test]
    async fn fetch_claims_retries_failures_on_other_nodes_and_stops_after_three_misses() {
        let path = temp_path("fetch");
        let claims = Arc::new(RegistrationClaims::default());
        claims.set_path(path.clone());
        let tx = registration_vector();
        let good = hash_of(&tx);
        let bad = [42u8; 32];
        let fetch = Arc::new(move |hash: [u8; 32]| {
            let tx = tx.clone();
            async move { if hash == good { Ok(tx) } else { Err(()) } }
        });
        let result = fetch_claims(claims.clone(), vec![good, bad], fetch.clone()).await;
        assert_eq!(result.verified, 1);
        assert_eq!(result.failed, 1);
        assert!(claims.claim(good).is_some());
        assert!(claims.claim(bad).is_none());
        assert_eq!(claims.session_requests(), 2);
        assert!(claims.can_attempt(bad));
        for _ in 0..2 {
            let result = fetch_claims(claims.clone(), vec![bad], fetch.clone()).await;
            assert_eq!(result.failed, 1);
        }
        assert_eq!(claims.session_requests(), 4);
        assert!(!claims.can_attempt(bad));
        let result = fetch_claims(claims.clone(), vec![bad], fetch).await;
        assert_eq!(result, FetchResult::default());
        assert_eq!(claims.session_requests(), 4);
        let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
    }

    #[test]
    fn cache_round_trips_only_verified_public_transaction_bytes() {
        let path = temp_path("roundtrip");
        let tx = registration_vector();
        let hash = hash_of(&tx);
        {
            let claims = RegistrationClaims::default();
            claims.set_path(path.clone());
            claims.insert(hash, tx.clone(), verify_claim(hash, &tx).expect("claim"));
            claims.save();
        }
        let saved = std::fs::read_to_string(&path).expect("cache file");
        assert!(saved.contains(&key_hex(&hash)));
        assert!(!saved.contains("phrase"));
        let reopened = RegistrationClaims::default();
        reopened.set_path(path.clone());
        let claim = reopened.claim(hash).expect("reloaded");
        assert_eq!(claim.outpoint.vout, 0);
        let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 1)]
    async fn offline_registration_loader_does_not_restart_while_held_and_releases_at_empty_list() {
        let path = temp_path("loader");
        let dir = path.parent().unwrap();
        let chain = Arc::new(Chain::default());
        chain
            .open_store_only(&crate::chain::ChainPaths {
                spv: dir.join("spv"),
                store: dir.join("wallet.db"),
                core_node: dir.join("node"),
                held_since: dir.join("held"),
            })
            .await
            .unwrap();
        chain.set_status(|s| {
            s.headers = Some(crate::sync::Stage {
                height: 77,
                target: 77,
                done: true,
            });
            s.masternodes = Some(crate::sync::Stage {
                height: 76,
                target: 77,
                done: true,
            });
        });
        // SDK shutdown needs a multi-thread runtime. Run the checks on its sole
        // worker so the empty-list loader cannot finish before the duplicate call.
        tokio::spawn(check_loader_restarts(chain.clone()))
            .await
            .unwrap();
        chain.stop().await;
    }

    async fn check_loader_restarts(chain: Arc<Chain>) {
        let claims = &chain.registration_claims;
        chain.start_registration_claims().await;
        assert!(!claims.loader_started.load(Ordering::SeqCst));
        chain.set_status(|s| s.masternodes.as_mut().unwrap().height = 77);
        for _ in 0..2 {
            chain.start_registration_claims().await;
            assert!(claims.loader_started.load(Ordering::SeqCst));
            // A duplicate must return before even taking the manager lock.
            let guard = chain.manager.lock().await;
            tokio::select! {biased;
                _=chain.start_registration_claims()=>{},
                _=tokio::task::yield_now()=>panic!("duplicate waited for manager"),
            }
            drop(guard);
            tokio::time::timeout(Duration::from_secs(5), async {
                while claims.loader_started.load(Ordering::SeqCst) {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .unwrap();
        }
        assert_eq!(claims.session_requests(), 0);
    }

    #[tokio::test]
    async fn offline_registration_foreign_claim_cannot_replace_a_pruned_registration() {
        let path = temp_path("foreign-claim");
        let claims = Arc::new(RegistrationClaims::default());
        claims.set_path(path.clone());
        let registration = registration_vector();
        let original = hash_of(&registration);
        let foreign = [37; 32];
        let fetch = Arc::new(move |_| std::future::ready(Ok(registration.clone())));
        assert_eq!(
            fetch_claims(claims.clone(), vec![original], fetch.clone())
                .await
                .verified,
            1
        );
        claims.retain(&BTreeSet::from([foreign]));
        assert_eq!(
            fetch_claims(claims.clone(), vec![foreign], fetch)
                .await
                .failed,
            1
        );
        let reopened = RegistrationClaims::default();
        reopened.set_path(path);
        for hash in [original, foreign] {
            assert!(claims.claim(hash).is_none());
            assert!(reopened.claim(hash).is_none());
        }
    }
}

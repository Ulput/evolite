//! The chain's side of the contracts cache (`platform/contracts`): Platform as the
//! cache's [`Source`] — versions and bodies with proofs — and every proved read kept and
//! registered in one place.

use std::time::Duration;

use super::*;
use crate::platform::contracts::fresh::{self, Source};
use crate::platform::contracts::{Cached, ContractCache};
use dpp::data_contract::DataContract;

/// Platform, read with proofs, for the cache.
struct Platform<'c> {
    chain: &'c Chain,
    /// The requests' settings; `None`: the SDK's.
    settings: Option<dash_sdk::RequestSettings>,
}

impl Source for Platform<'_> {
    async fn latest_versions(
        &self,
        ids: &[Identifier],
    ) -> Result<std::collections::HashMap<Identifier, u32>, String> {
        use dash_sdk::platform::FetchMany;
        use dash_sdk::platform::data_contracts_latest_versions::{
            DataContractLatestVersion, DataContractsLatestVersions,
        };
        self.chain.ready()?;
        let sdk = self.chain.sdk().await?;
        let versions: DataContractsLatestVersions = async {
            #[cfg(any(test, feature = "test-support"))]
            if let Ok(result) =
                offline::REPLIES.try_with(|r| r.borrow_mut().versions(ids, self.settings.is_some()))
            {
                return result;
            }
            DataContractLatestVersion::fetch_many_with_metadata(&sdk, ids.to_vec(), self.settings)
                .await
                .map(|(versions, _)| versions)
                .map_err(|e| format!("{e:?}"))
        }
        .await?;
        Ok(versions
            .0
            .iter()
            .filter_map(|(id, v)| Some((*id, v.as_ref()?.version)))
            .collect())
    }

    async fn fetch(&self, ids: &[Identifier]) -> Result<Vec<Arc<DataContract>>, String> {
        use dash_sdk::platform::FetchMany;
        self.chain.ready()?;
        let sdk = self.chain.sdk().await?;
        let contracts: dash_sdk::query_types::DataContracts = async {
            #[cfg(any(test, feature = "test-support"))]
            if let Ok(result) =
                offline::REPLIES.try_with(|r| r.borrow_mut().bodies(ids, self.settings.is_some()))
            {
                return result;
            }
            DataContract::fetch_many_with_metadata(&sdk, ids.to_vec(), self.settings)
                .await
                .map(|(contracts, _)| contracts)
                .map_err(|e| format!("{e:?}"))
        }
        .await?;
        Ok(contracts
            .into_iter()
            .filter_map(|(_, c)| c.map(Arc::new))
            .collect())
    }

    fn keep(&self, cache: &ContractCache, contract: Arc<DataContract>) -> Result<Cached, String> {
        self.chain.register(&contract);
        cache.put(contract, evolite_common::wall_secs() as i64)
    }
}

impl Chain {
    /// The network's contracts cache, once the store opened it.
    pub fn contracts(&self) -> Option<Arc<ContractCache>> {
        self.contracts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Registers a proved contract with the provider for this run (the SDK's answers about its
    /// documents and tokens are checked against it). Never waits for the network.
    pub(crate) fn register(&self, contract: &Arc<DataContract>) {
        let manager = self.manager.try_lock().ok().and_then(|m| m.clone());
        if let Some(provider) = manager.as_ref().and_then(|m| m.sdk().context_provider()) {
            use dash_sdk::platform::ContextProvider as _;
            provider.register_data_contract(contract.clone());
        }
    }

    /// Contract `id` checked against Platform within `within` (a read: a token's page 60 s, a
    /// collection's card 10 min). A body read from the disk is good for a read; a check that
    /// failed gives the one kept, `version_checked: false` (review condition 8).
    pub async fn fresh_cached(&self, id: Identifier, within: Duration) -> Result<Cached, String> {
        self.fresh_many(&[id], within, false)
            .await
            .pop()
            .unwrap_or_else(|| Err("not answered".into()))
    }

    /// Contract `id` for a write, or anything that counts money or amounts (review condition 1):
    /// its body proved in this run and its version checked now; anything less is an error.
    pub async fn fresh_proved(&self, id: Identifier) -> Result<Cached, String> {
        self.fresh_many(&[id], Duration::ZERO, true)
            .await
            .pop()
            .unwrap_or_else(|| Err("not answered".into()))
    }

    /// `ids` fresh within `within` (review condition 7): the stale ones' versions in one request,
    /// the bodies to read in one more; one flight per id.
    pub async fn fresh_many(
        &self,
        ids: &[Identifier],
        within: Duration,
        proved: bool,
    ) -> Vec<Result<Cached, String>> {
        self.fresh_many_with_settings(ids, within, proved, None)
            .await
    }

    /// Keep cache and proof rules identical while bounding NFT contract requests.
    pub(crate) async fn fresh_for_nfts(
        &self,
        id: Identifier,
        within: Duration,
        proved: bool,
    ) -> Result<Cached, String> {
        let settings = crate::platform::workshop_read::NFT_READ_SETTINGS;
        self.fresh_many_with_settings(&[id], within, proved, Some(settings))
            .await
            .pop()
            .unwrap_or_else(|| Err("not answered".into()))
    }

    async fn fresh_many_with_settings(
        &self,
        ids: &[Identifier],
        within: Duration,
        proved: bool,
        settings: Option<dash_sdk::RequestSettings>,
    ) -> Vec<Result<Cached, String>> {
        let Some(cache) = self.contracts() else {
            return ids
                .iter()
                .map(|_| Err("the contracts cache is not open".into()))
                .collect();
        };
        let now = evolite_common::wall_secs() as i64;
        fresh::fresh_many(
            &cache,
            &Platform {
                chain: self,
                settings,
            },
            ids,
            within.as_secs() as i64,
            proved,
            now,
        )
        .await
    }

    /// The contract and position of `token_id` for a write: the contract proved in this run and
    /// its own token id at that position checked (review conditions 1 and 9).
    pub async fn token_for_write(&self, token_id: &Identifier) -> Result<(Cached, u16), String> {
        let cache = self.contracts().ok_or("the contracts cache is not open")?;
        fresh::token_for_write(
            &cache,
            &Platform {
                chain: self,
                settings: None,
            },
            token_id,
            evolite_common::wall_secs() as i64,
        )
        .await
    }
}

/// An id as base58.
fn ident(s: &str) -> Result<Identifier, String> {
    Identifier::from_string(s, dpp::platform_value::string_encoding::Encoding::Base58)
        .map_err(|e| e.to_string())
}

/// A token to write to (TokenReader): its contract proved in this
/// run and its position the contract's own for this token id. Only [`Chain::token_to_write`]
/// makes one, and every token write takes one, so no position or contract from a file on the
/// disk reaches a signature.
#[derive(Clone, Debug)]
pub struct WriteToken {
    contract: Arc<DataContract>,
    position: u16,
}

impl WriteToken {
    #[cfg(test)]
    pub(crate) fn for_test(contract: Arc<DataContract>, position: u16) -> Self {
        Self { contract, position }
    }

    pub fn contract(&self) -> &Arc<DataContract> {
        &self.contract
    }

    pub fn contract_id(&self) -> Identifier {
        use dpp::data_contract::accessors::v0::DataContractV0Getters;
        self.contract.id()
    }

    pub fn position(&self) -> u16 {
        self.position
    }

    /// The token's settings as the proved contract has them.
    pub fn config(&self) -> Option<&dpp::data_contract::TokenConfiguration> {
        use dpp::data_contract::accessors::v1::DataContractV1Getters;
        self.contract.tokens().get(&self.position)
    }

    /// How many decimals the proved contract gives the token (review TokenReader, S1).
    pub fn decimals(&self) -> Option<u8> {
        use dpp::data_contract::associated_token::token_configuration::accessors::v0::TokenConfigurationV0Getters;
        use dpp::data_contract::associated_token::token_configuration_convention::accessors::v0::TokenConfigurationConventionV0Getters;
        self.config().map(|c| c.conventions().decimals())
    }
}

impl Chain {
    /// `token_id` (base58) to write to, through [`Self::token_for_write`]. `contract_hint` is
    /// the contract the wallet's list says it is in: read (proved) first when the cache does not
    /// know the token yet — a token followed before the cache — and only to find it; the
    /// position is still the proved contract's own.
    pub async fn token_to_write(
        &self,
        token_id: &str,
        contract_hint: &str,
    ) -> Result<WriteToken, String> {
        let token = ident(token_id)?;
        let checked = match self.token_for_write(&token).await {
            Ok(found) => found,
            Err(first) => {
                // Not kept yet: the hinted contract, proved and kept, then the same check.
                let hint = ident(contract_hint)?;
                self.fresh_proved(hint)
                    .await
                    .map_err(|e| format!("{first}; {e}"))?;
                self.token_for_write(&token).await?
            }
        };
        let (cached, position) = checked;
        Ok(WriteToken {
            contract: cached.contract,
            position,
        })
    }

    /// `token_id` (base58) to read by (the token page): its contract fresh within `within`, and
    /// its position the contract's own; the hint as in [`Self::token_to_write`].
    pub async fn token_to_read(
        &self,
        token_id: &str,
        contract_hint: &str,
        within: Duration,
    ) -> Result<(Cached, u16), String> {
        use dpp::data_contract::accessors::v1::DataContractV1Getters;
        let token = ident(token_id)?;
        let contract = match self.contracts().and_then(|c| c.token(&token)) {
            Some((contract, _)) => contract,
            None => ident(contract_hint)?,
        };
        let cached = self.fresh_cached(contract, within).await?;
        let position = cached
            .contract
            .tokens()
            .keys()
            .copied()
            .find(|p| cached.contract.token_id(*p).as_ref() == Some(&token))
            .ok_or("the token is not in its contract")?;
        Ok((cached, position))
    }
}

impl Chain {
    /// The contracts the wallet's list names (base58), in the cache: the kept ones as they are,
    /// the others read with proofs (TokenReader). In place of handing the list's bytes to the
    /// provider unproved. A failure is left: the contract is read
    /// again when it is used.
    pub async fn keep_contracts(&self, ids: &[String]) {
        let ids: Vec<Identifier> = ids.iter().filter_map(|id| ident(id).ok()).collect();
        if !ids.is_empty() {
            let _ = self.fresh_many(&ids, KEPT_FOR, false).await;
        }
    }
}

/// How long a contract the list names stays good without a version check when it is only kept
/// (a page or a write checks it again for itself).
const KEPT_FOR: Duration = Duration::from_secs(24 * 3600);

#[cfg(any(test, feature = "test-support"))]
mod offline {
    use super::*;

    use dash_sdk::platform::data_contracts_latest_versions::{
        DataContractLatestVersion, DataContractsLatestVersions,
    };
    use dash_sdk::query_types::DataContracts;
    use dpp::data_contract::accessors::v0::DataContractV0Getters;
    use std::cell::RefCell;

    tokio::task_local! {
        pub(super) static REPLIES: RefCell<Replies>;
    }

    /// The SDK's keyed answers, including missing items. Count version and body reads
    /// independently and retain whether the bounded NFT request settings were used.
    #[derive(Default)]
    pub(super) struct Replies {
        pub(super) contracts: HashMap<Identifier, DataContract>,
        pub(super) fail_versions: bool,
        pub(super) fail_bodies: bool,
        pub(super) calls: Vec<(&'static str, Identifier, bool)>,
    }

    impl Replies {
        pub fn versions(
            &mut self,
            ids: &[Identifier],
            nft: bool,
        ) -> Result<DataContractsLatestVersions, String> {
            assert_eq!(ids.len(), 1);
            let id = ids[0];
            self.calls.push(("version", id, nft));
            if self.fail_versions {
                return Err("version proof".into());
            }
            let version = self.contracts.get(&id).map(|c| DataContractLatestVersion {
                version: c.version(),
                data_contract: None,
            });
            Ok([(id, version)].into_iter().collect())
        }

        pub fn bodies(&mut self, ids: &[Identifier], nft: bool) -> Result<DataContracts, String> {
            assert_eq!(ids.len(), 1);
            let id = ids[0];
            self.calls.push(("body", id, nft));
            if self.fail_bodies {
                return Err("body proof".into());
            }
            Ok([(id, self.contracts.get(&id).cloned())]
                .into_iter()
                .collect())
        }
    }

    impl Chain {
        /// Release the wallet store and the cache's SQLite handles before fixture cleanup.
        pub async fn close_store_for_test(&self) {
            if self.store_open() {
                self.stop().await;
            }
            if let Some(cache) = self.contracts() {
                // Break the cache -> protocol callback -> SDK -> provider -> cache cycle.
                cache.set_protocol(Box::new(|| {
                    dpp::version::PlatformVersion::latest().protocol_version
                }));
                cache.close();
            }
        }
    }

    #[cfg(feature = "test-support")]
    impl Chain {
        /// Scope the SDK answers to the given read, without affecting other tasks.
        pub async fn with_contract_for_test<F: std::future::Future>(
            contract: Option<DataContract>,
            read: F,
        ) -> F::Output {
            let mut replies = Replies::default();
            if let Some(c) = contract {
                replies.contracts.insert(c.id(), c);
            }
            REPLIES.scope(RefCell::new(replies), read).await
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::addresses::tests::close_store;
    use super::offline::{REPLIES, Replies};
    use super::*;
    use crate::platform::tokens::info::test_contract;
    use dpp::data_contract::accessors::v0::{DataContractV0Getters, DataContractV0Setters};
    use dpp::data_contract::accessors::v1::DataContractV1Getters;
    use std::cell::RefCell;

    fn change(f: impl FnOnce(&mut Replies)) {
        REPLIES.with(|r| f(&mut r.borrow_mut()));
    }

    fn calls(expected: &[(&'static str, Identifier, bool)]) {
        change(|r| assert_eq!(std::mem::take(&mut r.calls), expected));
    }

    fn publish(c: &DataContract) {
        change(|r| {
            r.contracts.insert(c.id(), c.clone());
        });
    }

    fn contract(n: u8) -> DataContract {
        test_contract([n; 32], [71; 32], &[("beans", 2), ("coffee", 6)])
    }

    async fn open(name: &str) -> (Chain, ChainPaths) {
        let paths = super::super::addresses::tests::store_paths(name, true);
        let chain = Chain::default();
        chain.open_store_only(&paths).await.unwrap();
        chain.set_status(|s| {
            s.masternodes = Some(crate::sync::Stage {
                height: 1,
                target: 1,
                done: true,
            })
        });
        (chain, paths)
    }

    const FRESH: Duration = Duration::from_secs(600);

    #[tokio::test(flavor = "multi_thread")]
    async fn cache_path_checks_hints_and_the_proved_position_before_writing() {
        let (chain, paths) = open("token-cache-hints").await;
        REPLIES
            .scope(RefCell::default(), async {
                let cache = chain.contracts().unwrap();
                let c = contract(11);
                let id = c.id();
                let hint = id.to_string(Encoding::Base58);
                let token = c.token_id(1).unwrap();
                let name = token.to_string(Encoding::Base58);
                let other = contract(12);
                let wrong = other.id().to_string(Encoding::Base58);
                publish(&c);
                publish(&other);
                assert!(chain.token_to_read("!", &hint, FRESH).await.is_err());
                assert!(chain.token_to_write(&name, "!").await.is_err());
                assert!(chain.token_for_write(&token).await.is_err());
                calls(&[]);
                assert_eq!(
                    chain.token_to_read(&name, &wrong, FRESH).await.unwrap_err(),
                    "the token is not in its contract"
                );
                assert_eq!(
                    chain.token_to_write(&name, &wrong).await.unwrap_err(),
                    "the token is not among the contracts kept"
                );
                assert_eq!(cache.token(&token), None);
                calls(&[("body", other.id(), false), ("version", other.id(), false)]);
                let write = chain.token_to_write(&name, &hint).await.unwrap();
                assert_eq!(
                    (write.contract_id(), write.position(), write.decimals()),
                    (id, 1, Some(6))
                );
                assert_eq!(cache.token(&token), Some((id, 1)));
                assert!(cache.get(&id).unwrap().proved);
                calls(&[("body", id, false), ("version", id, false)]);
                let (cached, at) = chain.token_to_read(&name, &wrong, FRESH).await.unwrap();
                assert_eq!((cached.contract.id(), at), (id, 1));
                calls(&[]);
                assert_eq!(
                    chain.token_to_write(&name, "!").await.unwrap().position(),
                    1
                );
                calls(&[("version", id, false)]);
                let db = rusqlite::Connection::open(cache.path()).unwrap();
                assert_eq!(
                    db.execute(
                        "UPDATE token SET position=0 WHERE token_id=?1",
                        rusqlite::params![token.as_slice()]
                    )
                    .unwrap(),
                    1
                );
                drop(db);
                // Position zero is another real token. A read locates the requested token
                // in the body, while a write must refuse the inconsistent row.
                assert_eq!(chain.token_to_read(&name, &hint, FRESH).await.unwrap().1, 1);
                assert_eq!(
                    chain.token_for_write(&token).await.unwrap_err(),
                    "the token is not at that position of its contract"
                );
                assert_eq!(
                    chain.token_to_write(&name, &hint).await.unwrap_err(),
                    "the token is not at that position of its contract"
                );
                calls(&[("version", id, false); 4]);
            })
            .await;
        close_store(&chain, &paths).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn cache_path_refreshes_changed_versions_and_distinguishes_unchecked_from_absent() {
        let (chain, paths) = open("token-cache-fresh").await;
        REPLIES
            .scope(RefCell::default(), async {
                let cache = chain.contracts().unwrap();
                let mut c = contract(22);
                let id = c.id();
                publish(&c);
                let first = chain.fresh_proved(id).await.unwrap();
                assert!(first.proved && first.version_checked);
                assert_eq!(first.version, 1);
                assert_eq!(
                    chain
                        .fresh_for_nfts(id, FRESH, false)
                        .await
                        .unwrap()
                        .version,
                    1
                );
                calls(&[("body", id, false)]);
                cache.checked(&id, 0);
                let checked = chain.fresh_for_nfts(id, FRESH, true).await.unwrap();
                assert!(checked.version_checked && checked.checked_at > 0);
                calls(&[("version", id, true)]);
                cache.stale(&id);
                assert!(!cache.get(&id).unwrap().proved);
                assert!(chain.fresh_for_nfts(id, FRESH, true).await.unwrap().proved);
                calls(&[("body", id, true)]);
                c.set_version(2);
                publish(&c);
                let new = chain
                    .fresh_for_nfts(id, Duration::ZERO, true)
                    .await
                    .unwrap();
                assert_eq!(new.version, 2);
                assert_eq!(cache.get(&id).unwrap().contract.version(), 2);
                calls(&[("version", id, true), ("body", id, true)]);
                change(|r| r.fail_versions = true);
                let read = chain.fresh_cached(id, Duration::ZERO).await.unwrap();
                assert!(read.proved && !read.version_checked);
                assert_eq!(
                    chain.fresh_proved(id).await.unwrap_err(),
                    format!("{}version proof", fresh::VERSION_UNCHECKED)
                );
                calls(&[("version", id, false); 2]);
                change(|r| {
                    r.fail_versions = false;
                    r.contracts.clear();
                });
                assert_eq!(
                    chain.fresh_proved(id).await.unwrap_err(),
                    fresh::NOT_ON_PLATFORM
                );
                assert_eq!(cache.get(&id).unwrap().version, 2);
                calls(&[("version", id, false), ("body", id, false)]);
                let missing = Identifier::new([23; 32]);
                assert_eq!(
                    chain
                        .fresh_for_nfts(missing, FRESH, false)
                        .await
                        .unwrap_err(),
                    fresh::NOT_ON_PLATFORM
                );
                assert!(cache.get(&missing).is_none());
                calls(&[("body", missing, true)]);
            })
            .await;
        close_store(&chain, &paths).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn cache_path_disk_body_cannot_authorize_a_write_and_register_reaches_the_provider() {
        use dash_sdk::platform::ContextProvider as _;
        let (chain, paths) = open("token-cache-disk").await;
        let cache = chain.contracts().unwrap();
        let c = contract(33);
        let id = c.id();
        let token = c.token_id(0).unwrap();
        let name = token.to_string(Encoding::Base58);
        let hint = id.to_string(Encoding::Base58);
        // A separate cache simulates the previous run. This chain never proved its row.
        ContractCache::new(cache.path().to_owned())
            .put(Arc::new(c.clone()), evolite_common::wall_secs() as i64)
            .unwrap();
        assert!(!cache.get(&id).unwrap().proved);
        REPLIES
            .scope(RefCell::default(), async {
                let (read, position) = chain.token_to_read(&name, &hint, FRESH).await.unwrap();
                assert_eq!(position, 0);
                assert!(!read.proved);
                calls(&[]);
                change(|r| r.fail_bodies = true);
                assert_eq!(
                    chain.token_to_write(&name, &hint).await.unwrap_err(),
                    "body proof; body proof"
                );
                assert!(!cache.get(&id).unwrap().proved);
                calls(&[("body", id, false); 2]);
                change(|r| r.fail_bodies = false);
                publish(&c);
                let (proved, at) = chain.token_for_write(&token).await.unwrap();
                assert!(proved.proved && proved.version_checked);
                assert_eq!(at, 0);
                calls(&[("body", id, false)]);
                // A provider-only contract cannot have come from the SQLite fallback.
                let separate = Arc::new(contract(34));
                assert!(cache.get(&separate.id()).is_none());
                chain.register(&separate);
                let sdk = chain.sdk().await.unwrap();
                let provider = sdk.context_provider().unwrap();
                let known = provider
                    .get_data_contract(&separate.id(), sdk.version())
                    .unwrap()
                    .unwrap();
                assert!(Arc::ptr_eq(&known, &separate));
                assert!(cache.get(&separate.id()).is_none());
            })
            .await;
        drop(cache);
        close_store(&chain, &paths).await;
    }
}

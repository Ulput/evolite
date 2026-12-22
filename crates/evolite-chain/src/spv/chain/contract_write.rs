//! The chain as the contract module's network: a contract checked
//! and registered by the wallet's identity, signed by its CRITICAL key from this phrase.

use super::*;
use crate::platform::contract_v1::Draft;
use crate::platform::contract_v1::register::{
    self, Checked, Network, RegisterError, Registered, Seen,
};
use dpp::data_contract::DataContract;
use dpp::identity::identity_public_key::accessors::v0::IdentityPublicKeyGettersV0;
use dpp::identity::signer::Signer;
use dpp::identity::{KeyType, Purpose, SecurityLevel};

/// The chain, with the owner's signer and the SDK, for one check or registration.
struct Writer<'c> {
    chain: &'c Chain,
    wallet: &'c PlatformWallet,
    sdk: Arc<dash_sdk::Sdk>,
    signer: crate::key_signer::KeySigner,
    /// The owner has an enabled AUTHENTICATION · CRITICAL · ECDSA key the signer holds.
    critical: bool,
}

impl<'c> Writer<'c> {
    async fn new(
        chain: &'c Chain,
        wallet: &'c PlatformWallet,
        keys: &key_wallet::Wallet,
        owner: &Identifier,
    ) -> Result<Self, RegisterError> {
        chain.ready().map_err(RegisterError::Failed)?;
        let sdk = chain.sdk().await.map_err(RegisterError::Failed)?;
        let (identity, signer) = Chain::signing(wallet, keys, owner)
            .await
            .map_err(RegisterError::Failed)?;
        let critical = identity.public_keys().values().any(|k| {
            k.purpose() == Purpose::AUTHENTICATION
                && k.security_level() == SecurityLevel::CRITICAL
                && k.key_type() == KeyType::ECDSA_SECP256K1
                && k.disabled_at().is_none()
                && Signer::<IdentityPublicKey>::can_sign_with(&signer, k)
        });
        Ok(Writer {
            chain,
            wallet,
            sdk,
            signer,
            critical,
        })
    }
}

impl Network for Writer<'_> {
    async fn credits(&self, owner: &Identifier) -> Result<u64, String> {
        #[cfg(feature = "test-support")]
        if let Some(credits) = offline::with(self.chain, |net| net.credits) {
            return Ok(credits);
        }
        let credits = self
            .chain
            .identity_credits(self.wallet, owner, true)
            .await
            .ok_or_else(|| "the identity's credits were not read".to_owned())?;
        // The protocol is taken right after; learned with a proved read if this run
        // has none yet, not «wait for the sync» while synced.
        self.chain.known_protocol(&self.sdk).await;
        Ok(credits)
    }

    fn protocol(&self) -> Seen {
        #[cfg(feature = "test-support")]
        if let Some(protocol) = offline::with(self.chain, |net| net.protocol) {
            return Seen {
                verified: protocol,
                newer: false,
            };
        }
        let info = self.sdk.protocol_version_info();
        Seen {
            verified: info.verified_version,
            newer: info.newer_protocol_available,
        }
    }

    fn can_sign(&self, _: &Identifier) -> bool {
        self.critical
    }

    async fn nonce(&self, owner: &Identifier) -> Result<u64, String> {
        #[cfg(feature = "test-support")]
        if let Some(nonce) = offline::with(self.chain, |net| net.nonce) {
            return Ok(nonce);
        }
        self.sdk
            .get_identity_nonce(*owner, false, None)
            .await
            .map_err(|e| e.to_string())
    }

    async fn create(
        &self,
        owner: &Identifier,
        built: &crate::platform::contract_v1::Built,
    ) -> Result<DataContract, String> {
        #[cfg(feature = "test-support")]
        if let Some((key, nonce)) = offline::with(self.chain, |net| (net.key.clone(), net.nonce)) {
            use dpp::data_contract::accessors::v0::DataContractV0Setters;
            offline::verify_create(&self.signer, *owner, &built.contract, key, nonce + 1).await?;
            let mut contract = built.contract.clone();
            contract.set_id(DataContract::generate_data_contract_id_v0(owner, nonce + 1));
            return offline::with(self.chain, |net| {
                net.writes += 1;
                net.found = Some(contract.clone());
                net.credits -= 1234;
                if net.lost {
                    Err("response lost".into())
                } else {
                    Ok(contract)
                }
            })
            .expect("installed registration fixture");
        }
        self.wallet
            .identity()
            .create_data_contract_with_signer(
                owner,
                &built.documents_json,
                built.tokens_json.as_deref(),
                None,
                built.keywords_json.as_deref(),
                built.description.as_deref(),
                Some(&built.config_json),
                &self.signer,
            )
            .await
            .map_err(|e| e.to_string())
    }

    async fn fetch(&self, ids: &[Identifier]) -> Result<Vec<DataContract>, String> {
        use dash_sdk::platform::FetchMany;
        #[cfg(feature = "test-support")]
        if let Some(result) = offline::with(self.chain, |net| net.fetch(ids)) {
            return result;
        }
        let found: dash_sdk::query_types::DataContracts =
            DataContract::fetch_many(&self.sdk, ids.to_vec())
                .await
                .map_err(|e| e.to_string())?;
        Ok(found.into_values().flatten().collect())
    }

    fn keep(&self, contract: Arc<DataContract>) {
        self.chain.register(&contract);
        if let Some(cache) = self.chain.contracts() {
            let _ = cache.put(contract, evolite_common::wall_secs() as i64);
        }
    }
}

impl Chain {
    /// A contract of `owner` registered with a nonce after `nonce`, read with proof; kept in
    /// the contracts cache and the provider when found (a registration whose answer was lost).
    pub async fn registered_after(
        &self,
        owner: &Identifier,
        nonce: u64,
    ) -> Result<Option<Arc<DataContract>>, String> {
        use dash_sdk::platform::FetchMany;
        self.ready()?;
        let sdk = self.sdk().await?;
        let ids: Vec<Identifier> = (1..=3)
            .map(|ahead| DataContract::generate_data_contract_id_v0(owner, nonce + ahead))
            .collect();
        #[cfg(feature = "test-support")]
        let reply = offline::with(self, |net| net.fetch(&ids));
        let fetch = async {
            DataContract::fetch_many(&sdk, ids)
                .await
                .map_err(|e| e.to_string())
        };
        #[cfg(feature = "test-support")]
        let fetch = async {
            use dpp::data_contract::accessors::v0::DataContractV0Getters;
            match reply {
                Some(result) => Ok(result?
                    .into_iter()
                    .map(|c| (c.id(), Some(c)))
                    .collect::<dash_sdk::query_types::DataContracts>()),
                None => fetch.await,
            }
        };
        let found: dash_sdk::query_types::DataContracts = fetch.await?;
        let found = found
            .into_values()
            .flatten()
            .find(|c| {
                use dpp::data_contract::accessors::v0::DataContractV0Getters;
                c.owner_id() == *owner
            })
            .map(Arc::new);
        if let Some(c) = &found {
            self.register(c);
            if let Some(cache) = self.contracts() {
                let _ = cache.put(c.clone(), evolite_common::wall_secs() as i64);
            }
        }
        Ok(found)
    }

    /// The checks of registering `draft` as `owner`, before the password: its fee, and why it
    /// cannot go if it cannot (no CRITICAL key, the draft refused, too few credits).
    pub async fn check_contract(
        &self,
        wallet: &PlatformWallet,
        keys: &key_wallet::Wallet,
        owner: &Identifier,
        draft: &Draft,
    ) -> Checked {
        match Writer::new(self, wallet, keys, owner).await {
            Ok(writer) => register::check(&writer, owner, draft).await,
            Err(e) => Checked {
                fee: None,
                refusal: Some(e),
            },
        }
    }

    /// Register `draft` as `owner` (the same checks, then the write); the contract is in the
    /// contracts cache and the provider after it.
    pub async fn register_contract(
        &self,
        wallet: &PlatformWallet,
        keys: &key_wallet::Wallet,
        owner: &Identifier,
        draft: &Draft,
    ) -> Result<Registered, RegisterError> {
        let writer = Writer::new(self, wallet, keys, owner).await?;
        register::register(&writer, owner, draft).await
    }
}

/// Script only the SDK replies on the core test's current-thread runtime.
#[cfg(feature = "test-support")]
mod offline {
    use super::*;
    use dpp::data_contract::accessors::v0::DataContractV0Getters;

    /// Follow the SDK's PutContract construction, stopping before broadcast.
    pub(super) async fn verify_create(
        signer: &crate::key_signer::KeySigner,
        owner: Identifier,
        contract: &DataContract,
        key: IdentityPublicKey,
        nonce: u64,
    ) -> Result<(), String> {
        use dpp::state_transition::data_contract_create_transition::{
            DataContractCreateTransition, methods::DataContractCreateTransitionMethodsV0,
        };
        let identity = dpp::identity::PartialIdentity {
            id: owner,
            loaded_public_keys: BTreeMap::from([(key.id(), key.clone())]),
            balance: None,
            revision: None,
            not_found_public_keys: Default::default(),
        };
        let pv = dpp::version::PlatformVersion::get(14).map_err(|e| e.to_string())?;
        let mut st = DataContractCreateTransition::new_from_data_contract(
            contract.clone(),
            nonce,
            &identity,
            key.id(),
            signer,
            pv,
            None,
        )
        .await
        .map_err(|e| e.to_string())?;
        let bls = dpp::bls::native_bls::NativeBlsModule;
        st.verify_identity_signed_signature(&key, &bls, pv)
            .map_err(|e| e.to_string())?;
        let mut invalid = st
            .signature()
            .ok_or("unsigned contract")?
            .as_slice()
            .to_vec();
        invalid[10] ^= 1;
        assert!(st.set_signature(invalid.into()));
        assert!(st.verify_identity_signed_signature(&key, &bls, pv).is_err());
        Ok(())
    }

    pub(super) struct Replies {
        chain: std::sync::Weak<Chain>,
        pub key: IdentityPublicKey,
        pub credits: u64,
        pub protocol: Option<u32>,
        pub nonce: u64,
        pub lost: bool,
        pub found: Option<DataContract>,
        pub writes: usize,
    }

    impl Replies {
        pub fn fetch(&mut self, ids: &[Identifier]) -> Result<Vec<DataContract>, String> {
            if self.lost {
                self.lost = false;
                return Err("proof unavailable".into());
            }
            Ok(self
                .found
                .iter()
                .filter(|c| ids.contains(&c.id()))
                .cloned()
                .collect())
        }
    }

    // The core installs replies before spawning the operation on a Tokio worker.
    static REPLIES: std::sync::Mutex<Vec<Replies>> = std::sync::Mutex::new(Vec::new());

    pub(super) fn with<T>(chain: &Chain, f: impl FnOnce(&mut Replies) -> T) -> Option<T> {
        REPLIES
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter_mut()
            .find(|r| std::ptr::eq(r.chain.as_ptr(), chain))
            .map(f)
    }

    impl Chain {
        pub fn contract_replies_for_test(
            self: &Arc<Self>,
            key: IdentityPublicKey,
            credits: u64,
            protocol: Option<u32>,
            lost: bool,
        ) {
            let chain = Arc::downgrade(self);
            let mut fixtures = REPLIES.lock().unwrap_or_else(|e| e.into_inner());
            fixtures.retain(|r| r.chain.strong_count() > 0 && !r.chain.ptr_eq(&chain));
            fixtures.push(Replies {
                chain,
                key,
                credits,
                protocol,
                nonce: 7,
                lost,
                found: None,
                writes: 0,
            });
        }

        pub fn contract_writes_for_test(&self) -> usize {
            with(self, |r| r.writes).expect("registration fixture")
        }
    }
}

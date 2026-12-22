use crate::spv::chain::addresses::identity_withdrawal_document_id;
use std::path::Path;
use std::sync::Arc;

use dash_sdk::platform::Fetch;
use dpp::identity::accessors::IdentityGettersV0;
use dpp::identity::core_script::CoreScript;
use dpp::identity::identity_public_key::accessors::v0::IdentityPublicKeyGettersV0;
use dpp::identity::{Identity, IdentityPublicKey, KeyType, Purpose};
use dpp::prelude::Identifier;
use dpp::state_transition::StateTransition;
use dpp::state_transition::identity_credit_withdrawal_transition::methods::{
    IdentityCreditWithdrawalTransitionMethodsV0, PreferredKeyPurposeForSigningWithdrawal,
};
use dpp::state_transition::identity_credit_withdrawal_transition::{
    IdentityCreditWithdrawalTransition, MIN_CORE_FEE_PER_BYTE,
};
use dpp::version::PlatformVersion;
use dpp::withdrawal::{Pooling, min_withdrawal_amount_with_core_fee};
use evolite_api::features::{Feature, on};
use platform_wallet::PlatformWallet;

use super::Chain;
mod core_payout;
pub(in crate::spv::chain) use core_payout::PayoutCache;
mod restored;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RewardWithdrawalError {
    NetworkDisabled,
    InvalidDestination,
    InvalidAmount,
    InsufficientBalance,
    Unavailable,
    MissingPayoutKey,
    UnverifiedPayout,
    SignatureFailed,
    AlreadyPending,
    Persistence,
}

/// A locally signed transition. Its explicit output script binds the payout destination.
struct PreparedRewardWithdrawal {
    transition: StateTransition,
    attempt: RewardAttempt,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RewardWithdrawalOutcome {
    Unclear,
    Submitted(crate::journal::WithdrawalStatus),
}

#[derive(Clone, PartialEq, Eq)]
struct RewardAttempt {
    owner: Identifier,
    nonce: u64,
    amount: u64,
    balance_before: Option<u64>,
    script: Vec<u8>,
    hash: [u8; 32],
}

fn check_amount(
    amount: u64,
    balance: u64,
    version: &PlatformVersion,
) -> Result<(), RewardWithdrawalError> {
    let minimum = min_withdrawal_amount_with_core_fee(MIN_CORE_FEE_PER_BYTE, version);
    if !amount.is_multiple_of(1000)
        || !(minimum..=version.system_limits.max_withdrawal_amount).contains(&amount)
    {
        return Err(RewardWithdrawalError::InvalidAmount);
    }
    let reserve = version
        .fee_version
        .state_transition_min_fees
        .credit_withdrawal;
    if balance
        .checked_sub(amount)
        .is_none_or(|left| left < reserve)
    {
        return Err(RewardWithdrawalError::InsufficientBalance);
    }
    Ok(())
}

// SQLite INTEGER is signed; reject out-of-range network values and corrupt negative rows.
fn sql_integer(value: u64) -> Result<i64, RewardWithdrawalError> {
    i64::try_from(value).map_err(|_| RewardWithdrawalError::Persistence)
}

fn unsigned(value: i64, column: usize) -> rusqlite::Result<u64> {
    u64::try_from(value).map_err(|_| rusqlite::Error::IntegralValueOutOfRange(column, value))
}

fn read_unsigned(row: &rusqlite::Row<'_>, column: usize) -> rusqlite::Result<u64> {
    unsigned(row.get(column)?, column)
}

fn read_optional_unsigned(row: &rusqlite::Row<'_>, column: usize) -> rusqlite::Result<Option<u64>> {
    row.get::<_, Option<i64>>(column)?
        .map(|v| unsigned(v, column))
        .transpose()
}

struct RewardIdentity {
    identity: Identity,
    core_height: u32,
    known_node: bool,
}

impl RewardIdentity {
    /// Bind one proved identity to the current Core registration and a local
    /// payout path. Read the anchor again after resolving the wallet path.
    async fn review<A, S, P>(
        &self,
        anchor: impl Fn() -> A,
        script: impl FnOnce(dashcore::Txid, dashcore::BlockHash) -> S,
        path: impl FnOnce(Vec<u8>) -> P,
    ) -> Result<
        (
            evolite_api::RewardReview,
            &IdentityPublicKey,
            key_wallet::bip32::DerivationPath,
        ),
        RewardWithdrawalError,
    >
    where
        A: Future<Output = Result<dashcore::BlockHash, RewardWithdrawalError>> + Send,
        S: Future<Output = Result<dashcore::ScriptBuf, RewardWithdrawalError>> + Send,
        P: Future<Output = Result<key_wallet::bip32::DerivationPath, RewardWithdrawalError>> + Send,
    {
        use RewardWithdrawalError as Error;
        if !self.known_node {
            return Err(Error::MissingPayoutKey);
        }
        let owner = self.identity.id();
        let id = owner
            .to_string(dpp::platform_value::string_encoding::Encoding::Hex)
            .parse()
            .map_err(|_| Error::UnverifiedPayout)?;
        let tip = anchor().await?;
        let output = script(id, tip).await?;
        let (key, payout_hash) = payout_key(&self.identity, output.as_bytes())?;
        let path = path(output.into_bytes()).await?;
        if anchor().await? != tip {
            return Err(Error::UnverifiedPayout);
        }
        Ok((
            evolite_api::RewardReview {
                owner: owner.into_buffer(),
                core_height: self.core_height,
                block_hash: tip.to_byte_array(),
                transfer_key_id: key.id(),
                payout_hash,
                balance_credits: self.identity.balance(),
            },
            key,
            path,
        ))
    }

    async fn read(
        voting_only: Option<bool>,
        bound: bool,
        proof: impl std::future::Future<Output = Result<(Identity, u32), RewardWithdrawalError>>,
    ) -> Result<Self, RewardWithdrawalError> {
        if voting_only.is_none() && !bound {
            return Err(RewardWithdrawalError::UnverifiedPayout);
        }
        let (identity, core_height) = proof.await?;
        Ok(Self {
            identity,
            core_height,
            known_node: voting_only == Some(false),
        })
    }
}

async fn owner_history_if_authorized(
    has_wallet_key: bool,
    listing: impl std::future::Future<Output = Result<bool, RewardWithdrawalError>>,
) -> Result<Option<bool>, RewardWithdrawalError> {
    if has_wallet_key {
        listing.await.map(Some)
    } else {
        Ok(None)
    }
}

type Failure = RewardWithdrawalError;
type Receipt = Option<(crate::journal::WithdrawalStatus, u64)>;

// Only the SDK and SPV operations vary. Wallet ownership, proofs' height floor,
// review, signing and the SQLite transaction stay in the withdrawal path.
#[async_trait::async_trait]
trait RewardBackend: Sync {
    type Sdk: Send + Sync;
    async fn acquire(&self, chain: &Chain) -> Result<Self::Sdk, Failure>;
    fn version<'a>(&self, sdk: &'a Self::Sdk) -> &'a PlatformVersion;
    async fn identity(
        &self,
        sdk: &Self::Sdk,
        owner: Identifier,
    ) -> Result<(Option<Identity>, u64, u32), Failure>;
    async fn nonce(&self, sdk: &Self::Sdk, owner: Identifier) -> Result<u64, Failure>;
    async fn anchor(
        &self,
        chain: &Chain,
        wallet: &PlatformWallet,
        height: u32,
    ) -> Result<dashcore::BlockHash, Failure>;
    async fn payout(
        &self,
        chain: &Chain,
        sdk: &Self::Sdk,
        network: dashcore::Network,
        tip: (dashcore::Txid, dashcore::BlockHash),
        height: u32,
        retry: bool,
    ) -> Result<dashcore::ScriptBuf, Failure>;
    async fn refresh(
        &self,
        path: &Path,
        sdk: &Self::Sdk,
        owner: Identifier,
    ) -> Result<bool, Failure>;
    async fn wait_new_tip(&self, chain: &Chain, previous: u32) -> Option<()>;
    async fn broadcast(&self, sdk: &Self::Sdk, transition: StateTransition) -> Result<(), Failure>;
    async fn status(&self, chain: &Chain, attempt: &RewardAttempt) -> Result<Receipt, String>;
}

struct ChainRewardBackend;

#[async_trait::async_trait]
impl RewardBackend for ChainRewardBackend {
    type Sdk = Arc<dash_sdk::Sdk>;
    async fn acquire(&self, chain: &Chain) -> Result<Self::Sdk, Failure> {
        chain.sdk().await.map_err(|_| Failure::Unavailable)
    }
    fn version<'a>(&self, sdk: &'a Self::Sdk) -> &'a PlatformVersion {
        sdk.version()
    }
    async fn identity(
        &self,
        sdk: &Self::Sdk,
        owner: Identifier,
    ) -> Result<(Option<Identity>, u64, u32), Failure> {
        let (identity, metadata) = Identity::fetch_with_metadata(sdk.as_ref(), owner, None)
            .await
            .map_err(|_| Failure::Unavailable)?;
        Ok((identity, metadata.height, metadata.core_chain_locked_height))
    }
    async fn nonce(&self, sdk: &Self::Sdk, owner: Identifier) -> Result<u64, Failure> {
        sdk.get_identity_nonce(owner, true, None)
            .await
            .map_err(|_| Failure::Unavailable)
    }
    async fn anchor(
        &self,
        chain: &Chain,
        wallet: &PlatformWallet,
        height: u32,
    ) -> Result<dashcore::BlockHash, Failure> {
        core_payout::current_anchor(chain, wallet, height).await
    }
    async fn payout(
        &self,
        chain: &Chain,
        sdk: &Self::Sdk,
        network: dashcore::Network,
        (id, anchor): (dashcore::Txid, dashcore::BlockHash),
        height: u32,
        retry: bool,
    ) -> Result<dashcore::ScriptBuf, Failure> {
        core_payout::lookup(
            sdk,
            &chain.reward_payout_cache,
            network,
            id,
            anchor,
            height,
            retry,
        )
        .await
    }
    async fn refresh(
        &self,
        path: &Path,
        sdk: &Self::Sdk,
        owner: Identifier,
    ) -> Result<bool, Failure> {
        restored::refresh(path, sdk, owner).await
    }
    async fn wait_new_tip(&self, chain: &Chain, previous: u32) -> Option<()> {
        let manager = chain.manager().await.ok()?;
        loop {
            let progress = manager.spv().sync_progress().await?;
            if progress
                .chainlocks()
                .ok()?
                .live_chainlock()
                .is_some_and(|(height, _)| height > previous)
            {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        }
        Some(())
    }
    async fn broadcast(&self, sdk: &Self::Sdk, transition: StateTransition) -> Result<(), Failure> {
        use dash_sdk::platform::transition::broadcast::BroadcastStateTransition;
        transition
            .broadcast(sdk, None)
            .await
            .map(|_| ())
            .map_err(|_| Failure::Unavailable)
    }
    async fn status(&self, chain: &Chain, attempt: &RewardAttempt) -> Result<Receipt, String> {
        chain
            .identity_withdrawal_status(
                attempt.owner,
                attempt.nonce,
                attempt.amount,
                &attempt.script,
            )
            .await
    }
}

impl Chain {
    async fn reward_identity<B: RewardBackend>(
        &self,
        backend: &B,
        sdk: &B::Sdk,
        path: &Path,
        wallet: &PlatformWallet,
        owner: Identifier,
        typed: &std::collections::HashSet<[u8; 20]>,
    ) -> Result<RewardIdentity, RewardWithdrawalError> {
        use RewardWithdrawalError as Error;
        self.ready().map_err(|_| Error::Unavailable)?;
        let pro_tx = owner.to_string(dpp::platform_value::string_encoding::Encoding::Hex);
        let known = self
            .masternodes(wallet, typed)
            .await
            .nodes
            .into_iter()
            .find(|node| {
                node.pro_tx == pro_tx && node.kind == evolite_api::MasternodeKind::Evonode
            });
        let bound = known.is_none()
            && reward_owner_bound(&open_receipts(path)?, &wallet.wallet_id(), owner)?;
        RewardIdentity::read(
            known.map(|node| node.voting_only),
            bound,
            Self::proved_reward_balance(backend, sdk, path, owner),
        )
        .await
    }

    async fn proved_reward_balance<B: RewardBackend>(
        backend: &B,
        sdk: &B::Sdk,
        path: &Path,
        owner: Identifier,
    ) -> Result<(Identity, u32), RewardWithdrawalError> {
        use RewardWithdrawalError as Error;
        let (identity, proved_height, core_height) = backend.identity(sdk, owner).await?;
        let height: u64 = open_receipts(path)?
            .query_row(
                "SELECT MAX(
                    (SELECT COALESCE(MAX(proved_height),0) FROM reward_withdrawals WHERE owner=?1),
                    (SELECT COALESCE(MAX(proved_height),0) FROM reward_documents WHERE owner=?1))",
                [owner.as_slice()],
                |row| read_unsigned(row, 0),
            )
            .map_err(|_| Error::Persistence)?;
        if proved_height < height {
            return Err(Error::Unavailable);
        }
        Ok((identity.ok_or(Error::Unavailable)?, core_height))
    }

    async fn reward_path(
        wallet: Arc<PlatformWallet>,
        registered: Vec<u8>,
    ) -> Result<key_wallet::bip32::DerivationPath, RewardWithdrawalError> {
        use RewardWithdrawalError as Error;
        tokio::task::spawn_blocking(move || {
            wallet
                .masternode_withdrawal_keys(None, Some(&registered), None)
                .map(|found| found.transfer_key)
                .map_err(|_| ())
        })
        .await
        .map_err(|_| Error::Unavailable)?
        .map_err(|_| Error::Unavailable)?
        .ok_or(Error::MissingPayoutKey)
    }

    async fn review_payout<'a, B: RewardBackend>(
        &self,
        backend: &B,
        sdk: &B::Sdk,
        wallet: Arc<PlatformWallet>,
        state: &'a RewardIdentity,
        retry_failed_scan: bool,
    ) -> Result<
        (
            evolite_api::RewardReview,
            &'a IdentityPublicKey,
            key_wallet::bip32::DerivationPath,
        ),
        RewardWithdrawalError,
    > {
        if wallet.network() != crate::network::dash() {
            return Err(RewardWithdrawalError::UnverifiedPayout);
        }
        state
            .review(
                || backend.anchor(self, &wallet, state.core_height),
                |id, anchor| {
                    backend.payout(
                        self,
                        sdk,
                        wallet.network(),
                        (id, anchor),
                        state.core_height,
                        retry_failed_scan,
                    )
                },
                |script| Self::reward_path(wallet.clone(), script),
            )
            .await
    }

    /// On a transient DAPI error only, wait locally for a different verified tip
    /// inside the original scan deadline. Authenticate a fresh Platform identity
    /// before the single follow-up read on that tip.
    async fn review_for_read<B: RewardBackend>(
        &self,
        backend: &B,
        sdk: &B::Sdk,
        path: &Path,
        wallet: Arc<PlatformWallet>,
        state: &mut RewardIdentity,
        retry_failed_scan: bool,
    ) -> Option<evolite_api::RewardReview> {
        match self
            .review_payout(backend, sdk, wallet.clone(), state, retry_failed_scan)
            .await
        {
            Ok((review, _, _)) => return Some(review),
            Err(RewardWithdrawalError::Unavailable) => (),
            Err(_) => return None,
        }
        let owner = state.identity.id();
        let id = owner
            .to_string(dpp::platform_value::string_encoding::Encoding::Hex)
            .parse()
            .ok()?;
        let deadline = self.reward_payout_cache.try_lock().ok()?.retry_deadline(
            wallet.network(),
            id,
            state.core_height,
        )?;
        tokio::time::timeout_at(deadline, async {
            backend.wait_new_tip(self, state.core_height).await?;
            (state.identity, state.core_height) =
                Self::proved_reward_balance(backend, sdk, path, owner)
                    .await
                    .ok()?;
            self.review_payout(backend, sdk, wallet, state, false)
                .await
                .ok()
                .map(|(review, _, _)| review)
        })
        .await
        .ok()
        .flatten()
    }

    pub async fn masternode_rewards(
        &self,
        path: &Path,
        wallet: Arc<PlatformWallet>,
        owner: Identifier,
        retry_failed_scan: bool,
        typed: &std::collections::HashSet<[u8; 20]>,
        vault_id: &str,
    ) -> Result<evolite_api::MasternodeRewards, RewardWithdrawalError> {
        use RewardWithdrawalError as Error;
        if !on(Feature::MasternodeWithdraw, crate::network::current()) {
            return Err(Error::NetworkDisabled);
        }
        self.masternode_rewards_with(
            &ChainRewardBackend,
            path,
            wallet,
            owner,
            retry_failed_scan,
            typed,
            vault_id,
        )
        .await
    }

    #[allow(clippy::too_many_arguments, reason = "read request plus SDK")]
    async fn masternode_rewards_with(
        &self,
        backend: &impl RewardBackend,
        path: &Path,
        wallet: Arc<PlatformWallet>,
        owner: Identifier,
        retry_failed_scan: bool,
        typed: &std::collections::HashSet<[u8; 20]>,
        vault_id: &str,
    ) -> Result<evolite_api::MasternodeRewards, Failure> {
        use RewardWithdrawalError as Error;
        open_wallet_receipts(path, &wallet.wallet_id(), vault_id)?;
        let sdk = backend.acquire(self).await?;
        let mut state = self
            .reward_identity(backend, &sdk, path, &wallet, owner, typed)
            .await?;
        // A proved TRANSFER hash and its local spending path authorize history.
        // Its reconstructed script here never supplies evidence of Core's script type.
        let mut has_wallet_key = false;
        if state.known_node {
            for key in state.identity.public_keys().values().filter(|key| {
                key.purpose() == Purpose::TRANSFER
                    && !key.is_disabled()
                    && key.key_type() == KeyType::ECDSA_HASH160
            }) {
                let Ok(hash) = key.data().as_slice().try_into() else {
                    continue;
                };
                match Self::reward_path(wallet.clone(), super::p2pkh_of(hash)).await {
                    Ok(_) => {
                        has_wallet_key = true;
                        break;
                    }
                    Err(Error::MissingPayoutKey | Error::UnverifiedPayout) => {}
                    Err(error) => return Err(error),
                }
            }
        }
        if has_wallet_key {
            bind_reward_owner(&open_receipts(path)?, &wallet.wallet_id(), owner)?;
        }
        let bound = has_wallet_key
            || reward_owner_bound(&open_receipts(path)?, &wallet.wallet_id(), owner)?;
        if bound {
            self.recheck_recorded(backend, path, owner).await?;
        }
        let listing =
            owner_history_if_authorized(has_wallet_key, backend.refresh(path, &sdk, owner)).await;
        let history_complete = match listing {
            Ok(Some(_)) => true,
            Ok(None) | Err(Error::Unavailable) => false,
            Err(e) => return Err(e),
        };
        let history = if bound {
            self.reward_history(path, owner, &wallet).await?
        } else {
            Vec::new()
        };
        // A newly proved withdrawal may have spent the balance from the first read.
        if listing == Ok(Some(true)) {
            (state.identity, state.core_height) =
                Self::proved_reward_balance(backend, &sdk, path, owner).await?;
        }
        let review = if has_wallet_key {
            self.review_for_read(backend, &sdk, path, wallet, &mut state, retry_failed_scan)
                .await
        } else {
            None
        };
        let identity = state.identity;
        let version = backend.version(&sdk);
        let minimum = min_withdrawal_amount_with_core_fee(MIN_CORE_FEE_PER_BYTE, version);
        let reserve = version
            .fee_version
            .state_transition_min_fees
            .credit_withdrawal;
        let maximum = identity
            .balance()
            .saturating_sub(reserve)
            .min(version.system_limits.max_withdrawal_amount);
        Ok(evolite_api::MasternodeRewards {
            balance_credits: identity.balance(),
            core_fee_duffs: (dpp::withdrawal::core_fee_in_credits(MIN_CORE_FEE_PER_BYTE)
                .ok_or(Error::Unavailable)?
                / 1000) as i64,
            minimum_duffs: minimum.div_ceil(1000) as i64,
            maximum_duffs: (maximum / 1000) as i64,
            access: match review {
                Some(review) => evolite_api::RewardAccess::Ready(review),
                None if has_wallet_key => evolite_api::RewardAccess::UnverifiedPayout,
                None => evolite_api::RewardAccess::MissingKey,
            },
            pending: history.iter().any(|entry| entry.status.is_none()),
            history,
            history_complete,
        })
    }

    /// Only the payout key can commit the destination in the signed transition.
    #[allow(clippy::too_many_arguments, reason = "withdrawal request args")]
    async fn prepare_reward_withdrawal(
        &self,
        backend: &impl RewardBackend,
        path: &Path,
        wallet: Arc<PlatformWallet>,
        keys: &key_wallet::Wallet,
        owner: Identifier,
        amount: u64,
        destination: &str,
        review: Option<evolite_api::RewardReview>,
    ) -> Result<PreparedRewardWithdrawal, RewardWithdrawalError> {
        use RewardWithdrawalError as Error;
        if !on(Feature::MasternodeWithdraw, crate::network::current()) {
            return Err(Error::NetworkDisabled);
        }
        let address = destination
            .parse::<dashcore::Address<dashcore::address::NetworkUnchecked>>()
            .map_err(|_| Error::InvalidDestination)?
            .require_network(wallet.network())
            .map_err(|_| Error::InvalidDestination)?;
        let sdk = backend.acquire(self).await?;
        let expected = review.ok_or(Error::UnverifiedPayout)?;
        let state = self
            .reward_identity(backend, &sdk, path, &wallet, owner, &Default::default())
            .await?;
        let (current, reviewed_key, key_path) = self
            .review_payout(backend, &sdk, wallet.clone(), &state, false)
            .await?;
        if current != expected {
            return Err(Error::UnverifiedPayout);
        }
        let nonce = backend.nonce(&sdk, owner).await?;
        let (identity, core_height) =
            Self::proved_reward_balance(backend, &sdk, path, owner).await?;
        let payout_hash = current.payout_hash;
        let transfer_key = recheck_reward_key(&current, reviewed_key, &identity, core_height)?;
        check_amount(amount, identity.balance(), backend.version(&sdk))?;
        let mut signer = crate::key_signer::KeySigner::default();
        {
            let secret = keys
                .derive_private_key(&key_path)
                .map_err(|_| Error::MissingPayoutKey)?;
            let public = dashcore::PublicKey::new(secret.public_key());
            if dashcore::hashes::hash160::Hash::hash(&public.to_bytes()).to_byte_array()
                != payout_hash
            {
                return Err(Error::MissingPayoutKey);
            }
            signer.add_identity_public_keys([(transfer_key.clone(), *secret.to_bytes())]);
        }
        if backend
            .anchor(self, &wallet, current.core_height)
            .await?
            .to_byte_array()
            != current.block_hash
        {
            return Err(Error::UnverifiedPayout);
        }
        sign_withdrawal(
            &identity,
            transfer_key,
            signer,
            address.script_pubkey(),
            amount,
            nonce,
            backend.version(&sdk),
        )
        .await
    }
}

/// Revalidate the identity after the nonce read, before accessing a private key.
fn recheck_reward_key<'a>(
    review: &evolite_api::RewardReview,
    reviewed_key: &IdentityPublicKey,
    identity: &'a Identity,
    core_height: u32,
) -> Result<&'a IdentityPublicKey, RewardWithdrawalError> {
    let (key, _) = payout_key(identity, &super::p2pkh_of(&review.payout_hash))?;
    if identity.id().into_buffer() != review.owner
        || core_height != review.core_height
        || identity.balance() != review.balance_credits
        || key != reviewed_key
    {
        return Err(RewardWithdrawalError::UnverifiedPayout);
    }
    Ok(key)
}

fn payout_key<'a>(
    identity: &'a Identity,
    registered: &[u8],
) -> Result<(&'a IdentityPublicKey, [u8; 20]), RewardWithdrawalError> {
    let payout_hash = super::key_hash(registered).ok_or(RewardWithdrawalError::UnverifiedPayout)?;
    let key = identity
        .public_keys()
        .values()
        .find(|key| {
            !key.is_disabled()
                && key.purpose() == Purpose::TRANSFER
                && key.key_type() == KeyType::ECDSA_HASH160
                && key.data().as_slice() == payout_hash
        })
        .ok_or(RewardWithdrawalError::MissingPayoutKey)?;
    Ok((key, payout_hash))
}

async fn sign_withdrawal(
    identity: &Identity,
    transfer_key: &IdentityPublicKey,
    signer: crate::key_signer::KeySigner,
    script: dashcore::ScriptBuf,
    amount: u64,
    nonce: u64,
    version: &PlatformVersion,
) -> Result<PreparedRewardWithdrawal, RewardWithdrawalError> {
    use RewardWithdrawalError as Error;
    use dpp::state_transition::identity_credit_withdrawal_transition::accessors::IdentityCreditWithdrawalTransitionAccessorsV0;
    let transition = IdentityCreditWithdrawalTransition::try_from_identity(
        identity,
        Some(CoreScript::new(script)),
        amount,
        Pooling::Never,
        MIN_CORE_FEE_PER_BYTE,
        0,
        signer,
        Some(transfer_key),
        PreferredKeyPurposeForSigningWithdrawal::TransferOnly,
        nonce,
        version,
        None,
    )
    .await
    .map_err(|_| Error::SignatureFailed)?;
    let hash = transition
        .transaction_id()
        .map_err(|_| Error::SignatureFailed)?;
    let StateTransition::IdentityCreditWithdrawal(signed) = &transition else {
        return Err(Error::SignatureFailed);
    };
    let attempt = RewardAttempt {
        owner: signed.identity_id(),
        nonce: signed.nonce(),
        amount: signed.amount(),
        balance_before: Some(identity.balance()),
        script: signed
            .output_script()
            .ok_or(Error::SignatureFailed)?
            .as_bytes()
            .to_vec(),
        hash,
    };
    Ok(PreparedRewardWithdrawal {
        transition,
        attempt,
    })
}

fn reward_owner_bound(
    db: &rusqlite::Connection,
    wallet: &key_wallet_manager::WalletId,
    owner: Identifier,
) -> Result<bool, RewardWithdrawalError> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM reward_wallet_owners WHERE wallet=?1 AND owner=?2)",
        rusqlite::params![wallet.as_slice(), owner.as_slice()],
        |row| row.get(0),
    )
    .map_err(|_| RewardWithdrawalError::Persistence)
}

fn bind_reward_owner(
    db: &rusqlite::Connection,
    wallet: &key_wallet_manager::WalletId,
    owner: Identifier,
) -> Result<(), RewardWithdrawalError> {
    db.execute(
        "INSERT OR IGNORE INTO reward_wallet_owners(wallet,owner) VALUES(?1,?2)",
        rusqlite::params![wallet.as_slice(), owner.as_slice()],
    )
    .map(|_| ())
    .map_err(|_| RewardWithdrawalError::Persistence)
}

/// The caller supplies the identity of the unlocked vault beside this receipt file.
/// Legacy rows belonged to that vault before individual records stored a wallet id.
fn open_wallet_receipts(
    path: &Path,
    wallet: &key_wallet_manager::WalletId,
    vault_id: &str,
) -> Result<rusqlite::Connection, RewardWithdrawalError> {
    use RewardWithdrawalError::Persistence;
    let expected =
        Identifier::new(*wallet).to_string(dpp::platform_value::string_encoding::Encoding::Hex);
    if expected != vault_id {
        return Err(Persistence);
    }
    let mut db = open_receipts(path)?;
    let version = |db: &rusqlite::Connection| {
        db.pragma_query_value(None, "user_version", |r| r.get::<_, u32>(0))
    };
    if version(&db).map_err(|_| Persistence)? == 2 {
        let tx = db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|_| Persistence)?;
        if version(&tx).map_err(|_| Persistence)? == 2 {
            tx.execute(
                "INSERT INTO reward_wallet_owners(wallet,owner)
                SELECT ?1, old.owner FROM (
                    SELECT owner FROM reward_withdrawals UNION SELECT owner FROM reward_documents
                ) AS old WHERE NOT EXISTS (
                    SELECT 1 FROM reward_wallet_owners AS bound WHERE bound.owner=old.owner
                )",
                [wallet.as_slice()],
            )
            .map_err(|_| Persistence)?;
            tx.pragma_update(None, "user_version", 3u32)
                .map_err(|_| Persistence)?;
        }
        tx.commit().map_err(|_| Persistence)?;
    }
    Ok(db)
}

fn open_receipts(path: &Path) -> Result<rusqlite::Connection, RewardWithdrawalError> {
    use rusqlite::TransactionBehavior;
    let mut db =
        rusqlite::Connection::open(path).map_err(|_| RewardWithdrawalError::Persistence)?;
    let initialize = |db: &mut rusqlite::Connection| -> rusqlite::Result<()> {
        db.execute_batch("PRAGMA synchronous=FULL")?;
        if matches!(
            db.pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))?,
            2 | 3
        ) {
            return Ok(());
        }
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let version = tx.pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))?;
        match version {
            0 | 1 => (),
            2 | 3 => return Ok(()),
            _ => return Err(rusqlite::Error::InvalidQuery),
        }
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS reward_withdrawals (
           tx_hash BLOB PRIMARY KEY NOT NULL, owner BLOB NOT NULL,
           nonce BLOB NOT NULL, amount INTEGER NOT NULL, script BLOB NOT NULL,
           created_at INTEGER NOT NULL DEFAULT (unixepoch()), status INTEGER, proved_height INTEGER,
           balance_before INTEGER, fee_credits INTEGER
         );
         CREATE UNIQUE INDEX IF NOT EXISTS pending_reward_withdrawal
           ON reward_withdrawals(owner) WHERE status IS NULL;
         CREATE TABLE IF NOT EXISTS reward_documents (
           id BLOB PRIMARY KEY NOT NULL, owner BLOB NOT NULL, amount INTEGER NOT NULL,
           script BLOB NOT NULL, created_at INTEGER NOT NULL, status INTEGER NOT NULL,
           proved_height INTEGER NOT NULL, tx_index BLOB, core_fee INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS reward_documents_owner ON reward_documents(owner);
         CREATE TABLE IF NOT EXISTS reward_history_reads (
           owner BLOB PRIMARY KEY NOT NULL, started INTEGER NOT NULL, finished INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS reward_receipt_reads (
           owner BLOB PRIMARY KEY NOT NULL, started INTEGER NOT NULL
         );",
        )?;
        for (column, alter) in [
            (
                "balance_before",
                "ALTER TABLE reward_withdrawals ADD COLUMN balance_before INTEGER",
            ),
            (
                "fee_credits",
                "ALTER TABLE reward_withdrawals ADD COLUMN fee_credits INTEGER",
            ),
        ] {
            let exists: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_info('reward_withdrawals') WHERE name=?1)", [column], |row| row.get(0))?;
            if !exists {
                tx.execute_batch(alter)?;
            }
        }
        // Earlier development databases derived these from two balances, which
        // cannot establish how much one transition cost.
        if version == 0 {
            tx.execute_batch(
                "UPDATE reward_withdrawals SET fee_credits=NULL WHERE fee_credits IS NOT NULL",
            )?;
        }
        tx.execute_batch(
            "CREATE TABLE reward_wallet_owners (
            wallet BLOB NOT NULL, owner BLOB NOT NULL, PRIMARY KEY(wallet, owner)
        ); PRAGMA user_version=2",
        )?;
        tx.commit()
    };
    initialize(&mut db).map_err(|_| RewardWithdrawalError::Persistence)?;
    Ok(db)
}

impl RewardAttempt {
    fn last_request(
        db: &rusqlite::Connection,
        owner: Identifier,
    ) -> Result<i64, RewardWithdrawalError> {
        db.query_row(
            "SELECT COALESCE(MAX(rowid),0) FROM reward_withdrawals WHERE owner=?1",
            [owner.as_slice()],
            |row| row.get(0),
        )
        .map_err(|_| RewardWithdrawalError::Persistence)
    }

    fn reserve(
        &self,
        db: &rusqlite::Connection,
        previous_request: i64,
    ) -> Result<(), RewardWithdrawalError> {
        let n = db
            .execute(
                "INSERT INTO reward_withdrawals (tx_hash,owner,nonce,amount,script,balance_before)
             SELECT ?1,?2,?3,?4,?5,?7 WHERE
               (SELECT COALESCE(MAX(rowid),0) FROM reward_withdrawals WHERE owner=?2)=?6
             ON CONFLICT DO NOTHING",
                rusqlite::params![
                    self.hash.as_slice(),
                    self.owner.as_slice(),
                    self.nonce.to_be_bytes().as_slice(),
                    sql_integer(self.amount)?,
                    &self.script,
                    previous_request,
                    self.balance_before.map(sql_integer).transpose()?
                ],
            )
            .map_err(|_| RewardWithdrawalError::Persistence)?;
        if n == 1 {
            Ok(())
        } else {
            Err(RewardWithdrawalError::AlreadyPending)
        }
    }

    fn mark_proved(
        &self,
        db: &rusqlite::Connection,
        status: crate::journal::WithdrawalStatus,
        height: u64,
    ) -> Result<(), RewardWithdrawalError> {
        use crate::journal::WithdrawalStatus::*;
        let code = match status {
            Queued => 0,
            Pooled => 1,
            Broadcasted => 2,
            Complete => 3,
            Expired => 4,
            Failed => 5,
        };
        db.execute(
            "UPDATE reward_withdrawals SET status=?1,proved_height=?3 WHERE tx_hash=?2
             AND (status IS NULL OR (status NOT IN (3,5) AND proved_height<?3))",
            rusqlite::params![code, self.hash.as_slice(), sql_integer(height)?],
        )
        .map_err(|_| RewardWithdrawalError::Persistence)?;
        Ok(())
    }

    fn saved_outcome(
        &self,
        db: &rusqlite::Connection,
    ) -> Result<RewardWithdrawalOutcome, RewardWithdrawalError> {
        let code: Option<u64> = db
            .query_row(
                "SELECT status FROM reward_withdrawals WHERE tx_hash=?1",
                [self.hash.as_slice()],
                |row| read_optional_unsigned(row, 0),
            )
            .map_err(|_| RewardWithdrawalError::Persistence)?;
        match code {
            None => Ok(RewardWithdrawalOutcome::Unclear),
            Some(code) => crate::journal::WithdrawalStatus::of(code)
                .map(RewardWithdrawalOutcome::Submitted)
                .ok_or(RewardWithdrawalError::Persistence),
        }
    }

    fn pending(
        db: &rusqlite::Connection,
        owner: Identifier,
    ) -> Result<Option<Self>, RewardWithdrawalError> {
        use rusqlite::OptionalExtension;
        db.query_row("SELECT tx_hash,nonce,amount,script,balance_before FROM reward_withdrawals WHERE owner=?1 AND status IS NULL",
            [owner.as_slice()], |row| Ok(Self {
                owner, hash: row.get(0)?, nonce: u64::from_be_bytes(row.get(1)?),
                amount: read_unsigned(row,2)?, script: row.get(3)?, balance_before: read_optional_unsigned(row,4)?,
            }),
        ).optional().map_err(|_| RewardWithdrawalError::Persistence)
    }

    fn history(
        db: &rusqlite::Connection,
        owner: Identifier,
    ) -> rusqlite::Result<Vec<(Self, evolite_api::MasternodeWithdrawal)>> {
        let mut query = db.prepare("SELECT tx_hash,nonce,amount,script,created_at,status,balance_before,fee_credits FROM reward_withdrawals WHERE owner=?1 ORDER BY rowid DESC")?;
        query
            .query_map([owner.as_slice()], |row| {
                let attempt = Self {
                    owner,
                    hash: row.get(0)?,
                    nonce: u64::from_be_bytes(row.get(1)?),
                    amount: read_unsigned(row, 2)?,
                    balance_before: read_optional_unsigned(row, 6)?,
                    script: row.get(3)?,
                };
                let status = read_optional_unsigned(row, 5)?
                    .map(|code| {
                        crate::journal::WithdrawalStatus::of(code)
                            .map(|status| status.shown())
                            .ok_or(rusqlite::Error::IntegralValueOutOfRange(5, code as i64))
                    })
                    .transpose()?;
                let entry = evolite_api::MasternodeWithdrawal {
                    net_duffs: None,
                    document_id: identity_withdrawal_document_id(
                        owner,
                        attempt.nonce,
                        &attempt.script,
                    )
                    .to_buffer(),
                    at: row.get(4)?,
                    to: dashcore::Address::from_script(
                        &dashcore::ScriptBuf::from(attempt.script.clone()),
                        crate::network::dash(),
                    )
                    .map_err(|e| {
                        rusqlite::Error::FromSqlConversionFailure(
                            3,
                            rusqlite::types::Type::Blob,
                            Box::new(e),
                        )
                    })?
                    .to_string(),
                    amount: (attempt.amount / 1000) as i64,
                    fee_credits: read_optional_unsigned(row, 7)?,
                    payout_txid: None,
                    status,
                };
                Ok((attempt, entry))
            })?
            .collect()
    }
}

impl Chain {
    /// Reserve the signed operation on disk before giving its bytes to any network transport.
    /// A transport error still requires the same proof as a successful response.
    #[allow(clippy::too_many_arguments, reason = "public withdrawal handler")]
    pub async fn withdraw_rewards(
        &self,
        path: &Path,
        wallet: Arc<PlatformWallet>,
        keys: &key_wallet::Wallet,
        owner: Identifier,
        amount: u64,
        destination: &str,
        review: Option<evolite_api::RewardReview>,
    ) -> Result<([u8; 32], RewardWithdrawalOutcome), RewardWithdrawalError> {
        if !on(Feature::MasternodeWithdraw, crate::network::current()) {
            return Err(RewardWithdrawalError::NetworkDisabled);
        }
        self.withdraw_rewards_with(
            &ChainRewardBackend,
            path,
            wallet,
            keys,
            owner,
            amount,
            destination,
            review,
        )
        .await
    }

    #[allow(clippy::too_many_arguments, reason = "withdrawal plus SDK")]
    async fn withdraw_rewards_with(
        &self,
        backend: &impl RewardBackend,
        path: &Path,
        wallet: Arc<PlatformWallet>,
        keys: &key_wallet::Wallet,
        owner: Identifier,
        amount: u64,
        destination: &str,
        review: Option<evolite_api::RewardReview>,
    ) -> Result<([u8; 32], RewardWithdrawalOutcome), Failure> {
        let previous_request = RewardAttempt::last_request(&open_receipts(path)?, owner)?;
        if RewardAttempt::pending(&open_receipts(path)?, owner)?.is_some() {
            return Err(RewardWithdrawalError::AlreadyPending);
        }
        let wallet_id = wallet.wallet_id();
        let prepared = self
            .prepare_reward_withdrawal(
                backend,
                path,
                wallet,
                keys,
                owner,
                amount,
                destination,
                review,
            )
            .await?;
        let sdk = backend.acquire(self).await?;
        {
            let mut db = open_receipts(path)?;
            let tx = db
                .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
                .map_err(|_| RewardWithdrawalError::Persistence)?;
            bind_reward_owner(&tx, &wallet_id, owner)?;
            prepared.attempt.reserve(&tx, previous_request)?;
            tx.commit()
                .map_err(|_| RewardWithdrawalError::Persistence)?;
        }
        let _response = backend.broadcast(&sdk, prepared.transition).await;
        let id = identity_withdrawal_document_id(
            owner,
            prepared.attempt.nonce,
            &prepared.attempt.script,
        );
        let outcome = self
            .check_reward_receipt(backend, path, &prepared.attempt)
            .await
            .unwrap_or(RewardWithdrawalOutcome::Unclear);
        Ok((id.into_buffer(), outcome))
    }

    /// Reconcile unfinished payouts without constructing or broadcasting another transition.
    async fn recheck_recorded(
        &self,
        backend: &impl RewardBackend,
        path: &Path,
        owner: Identifier,
    ) -> Result<(), RewardWithdrawalError> {
        let unfinished = {
            let db = open_receipts(path)?;
            restored::reconcile_recorded(&db, owner)?;
            let unfinished: Vec<_> = RewardAttempt::history(&db, owner)
                .map_err(|_| RewardWithdrawalError::Persistence)?
                .into_iter()
                .filter(|(_, row)| {
                    !matches!(
                        row.status,
                        Some(
                            evolite_api::WithdrawalState::Complete
                                | evolite_api::WithdrawalState::Failed
                        )
                    )
                })
                .collect();
            if unfinished.is_empty() {
                return Ok(());
            }
            let refresh = db
                .execute(
                    "INSERT INTO reward_receipt_reads(owner,started) VALUES (?1,unixepoch())
                 ON CONFLICT(owner) DO UPDATE SET started=excluded.started
                 WHERE started<=excluded.started-120 OR started>excluded.started",
                    [owner.as_slice()],
                )
                .map_err(|_| RewardWithdrawalError::Persistence)?;
            if refresh == 0 {
                return Ok(());
            }
            unfinished
        };
        for (attempt, _) in unfinished {
            self.check_reward_receipt(backend, path, &attempt).await?;
        }
        Ok(())
    }

    /// Read only this wallet's bound receipts from disk. No SDK lookup or owner listing.
    pub fn recorded_masternode_withdrawals(
        path: &Path,
        wallet: &key_wallet_manager::WalletId,
        vault_id: &str,
        network: evolite_api::Network,
        stored: &[key_wallet::managed_account::transaction_record::TransactionRecord],
    ) -> Result<Vec<evolite_api::MasternodeWithdrawal>, RewardWithdrawalError> {
        if !on(Feature::MasternodeWithdraw, network)
            || !path
                .try_exists()
                .map_err(|_| RewardWithdrawalError::Persistence)?
        {
            return Ok(Vec::new());
        }
        let db = open_wallet_receipts(path, wallet, vault_id)?;
        Self::recorded_for_wallet(&db, wallet, stored)
    }

    fn recorded_for_wallet(
        db: &rusqlite::Connection,
        wallet: &key_wallet_manager::WalletId,
        stored: &[key_wallet::managed_account::transaction_record::TransactionRecord],
    ) -> Result<Vec<evolite_api::MasternodeWithdrawal>, RewardWithdrawalError> {
        let mut query = db
            .prepare("SELECT owner FROM reward_wallet_owners WHERE wallet=?1")
            .map_err(|_| RewardWithdrawalError::Persistence)?;
        let owners = query
            .query_map([wallet.as_slice()], |row| row.get::<_, [u8; 32]>(0))
            .map_err(|_| RewardWithdrawalError::Persistence)?;
        let mut rows = Vec::new();
        for owner in owners {
            let owner = Identifier::new(owner.map_err(|_| RewardWithdrawalError::Persistence)?);
            restored::reconcile_recorded(db, owner)?;
            let local = RewardAttempt::history(db, owner)
                .map_err(|_| RewardWithdrawalError::Persistence)?;
            rows.extend(restored::merge(db, owner, local, stored.iter())?);
        }
        Ok(rows)
    }

    async fn reward_history(
        &self,
        path: &Path,
        owner: Identifier,
        wallet: &PlatformWallet,
    ) -> Result<Vec<evolite_api::MasternodeWithdrawal>, RewardWithdrawalError> {
        let local = {
            let db = open_receipts(path)?;
            restored::reconcile_recorded(&db, owner)?;
            RewardAttempt::history(&db, owner).map_err(|_| RewardWithdrawalError::Persistence)?
        };
        let stored = self.stored_history();
        let manager = wallet.wallet_manager().read().await;
        let live = manager
            .get_wallet_and_info(&wallet.wallet_id())
            .into_iter()
            .flat_map(|(_, info)| info.core_wallet.accounts.all_accounts())
            .flat_map(|account| account.transactions().values());
        restored::merge(
            &open_receipts(path)?,
            owner,
            local,
            stored.iter().chain(live),
        )
    }

    async fn check_reward_receipt(
        &self,
        backend: &impl RewardBackend,
        path: &Path,
        attempt: &RewardAttempt,
    ) -> Result<RewardWithdrawalOutcome, RewardWithdrawalError> {
        let status = backend
            .status(self, attempt)
            .await
            // default-ok: an unread status proves nothing; the saved outcome stays Unclear
            .unwrap_or(None);
        // A balance proof can include another withdrawal or reward. Only a
        // transaction-specific fee proof could attribute a charge to this request.
        let saved = open_receipts(path).and_then(|db| {
            if let Some((proved, height)) = status {
                attempt.mark_proved(&db, proved, height)?;
            }
            attempt.saved_outcome(&db)
        });
        Ok(saved.unwrap_or(RewardWithdrawalOutcome::Unclear))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reward_receipt_numbers_reject_negative_and_overflowing_sqlite_values() {
        let db = rusqlite::Connection::open_in_memory().unwrap();
        let max = i64::MAX as u64;
        assert_eq!(sql_integer(max).unwrap(), i64::MAX);
        assert!(sql_integer(max + 1).is_err());
        assert_eq!(
            db.query_row("SELECT ?1", [i64::MAX], |r| read_unsigned(r, 0))
                .unwrap(),
            max
        );
        assert!(
            db.query_row("SELECT -1", [], |r| read_unsigned(r, 0))
                .is_err()
        );
        assert!(
            db.query_row("SELECT -1", [], |r| read_optional_unsigned(r, 0))
                .is_err()
        );
        assert_eq!(
            db.query_row("SELECT NULL", [], |r| read_optional_unsigned(r, 0))
                .unwrap(),
            None
        );
    }

    #[tokio::test]
    async fn legacy_pending_reward_recovers_from_a_cached_proof_after_the_key_changes() {
        use crate::journal::WithdrawalStatus;
        use crate::spv::chain::addresses::identity_withdrawal_document_id;
        let paths =
            super::super::super::addresses::tests::store_paths("legacy-reward-receipt", true);
        std::fs::create_dir_all(paths.store.parent().unwrap()).unwrap();
        let hash = [7u8; 32];
        let owner = Identifier::new([2; 32]);
        let script =
            dashcore::ScriptBuf::new_p2pkh(&dashcore::PubkeyHash::from_byte_array([3; 20]))
                .to_bytes();
        {
            let old = rusqlite::Connection::open(&paths.store).unwrap();
            old.execute_batch("CREATE TABLE reward_withdrawals(tx_hash BLOB PRIMARY KEY NOT NULL, owner BLOB NOT NULL,
                nonce BLOB NOT NULL,amount INTEGER NOT NULL,script BLOB NOT NULL,
                created_at INTEGER NOT NULL DEFAULT (unixepoch()),status INTEGER,proved_height INTEGER)").unwrap();
            old.execute("INSERT INTO reward_withdrawals(tx_hash,owner,nonce,amount,script) VALUES (?1,?2,?3,2000000,?4)",
                rusqlite::params![hash.as_slice(),owner.as_slice(),9u64.to_be_bytes().as_slice(), &script]).unwrap();
        }
        let db = open_receipts(&paths.store).unwrap();
        let attempt = RewardAttempt::pending(&db, owner).unwrap().unwrap();
        assert_eq!(attempt.balance_before, None);
        let listing = async { panic!("no owner listing without a wallet key") };
        assert_eq!(
            owner_history_if_authorized(false, listing).await.unwrap(),
            None
        );
        assert_eq!(
            owner_history_if_authorized(true, async { Ok(true) })
                .await
                .unwrap(),
            Some(true)
        );
        let id = identity_withdrawal_document_id(owner, 9, &script);
        db.execute("INSERT INTO reward_documents(id,owner,amount,script,created_at,status,proved_height,core_fee)
             VALUES(?1,?2,2000001,?3,10,3,22,190000)",rusqlite::params![id.as_slice(),owner.as_slice(),&script]).unwrap();
        restored::reconcile_recorded(&db, owner).unwrap();
        assert_eq!(
            attempt.saved_outcome(&db).unwrap(),
            RewardWithdrawalOutcome::Unclear
        );
        db.execute("UPDATE reward_documents SET amount=2000000", [])
            .unwrap();
        // A v1 vault has receipts and proved documents but no per-row wallet id.
        db.execute_batch("DROP TABLE reward_wallet_owners; PRAGMA user_version=1")
            .unwrap();
        let wallet = [3u8; 32];
        let vault_id = "03".repeat(32);
        let read = |key| {
            Chain::recorded_masternode_withdrawals(
                &paths.store,
                key,
                &vault_id,
                evolite_api::Network::Testnet,
                &[],
            )
        };
        assert!(read(&[4; 32]).is_err());
        let rows = read(&wallet).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].document_id, id.to_buffer());
        assert_eq!(rows[0].status, Some(evolite_api::WithdrawalState::Complete));
        assert!(read(&[4; 32]).is_err());
        assert_eq!(read(&wallet).unwrap(), rows);
        attempt
            .mark_proved(&db, WithdrawalStatus::Queued, 19)
            .unwrap();
        assert_eq!(
            attempt.saved_outcome(&db).unwrap(),
            RewardWithdrawalOutcome::Submitted(WithdrawalStatus::Complete)
        );
        let history = RewardAttempt::history(&db, owner).unwrap();
        assert_eq!(history[0].1.fee_credits, None);
    }

    #[tokio::test]
    async fn reward_balance_of_an_imported_voting_node_needs_no_previous_withdrawal() {
        let proof = async {
            Ok((
                Identity::V0(dpp::identity::v0::IdentityV0 {
                    id: Identifier::new([2; 32]),
                    public_keys: Default::default(),
                    balance: 250_000_000_000,
                    revision: 1,
                }),
                15,
            ))
        };
        let state = RewardIdentity::read(Some(true), false, proof)
            .await
            .unwrap();
        assert_eq!(state.identity.balance(), 250_000_000_000);
        assert_eq!(state.core_height, 15);
        assert!(!state.known_node);
        assert!(matches!(
            RewardIdentity::read(None, false, async {
                panic!("an unrelated node does not start a balance read")
            })
            .await,
            Err(RewardWithdrawalError::UnverifiedPayout)
        ));
    }

    fn test_identity(key: IdentityPublicKey) -> Identity {
        Identity::V0(dpp::identity::v0::IdentityV0 {
            id: Identifier::new([2; 32]),
            public_keys: [(key.id(), key)].into(),
            balance: 250_000_000_000,
            revision: 1,
        })
    }

    #[tokio::test]
    async fn reward_withdrawal_receipt_matches_the_signed_transition() {
        use dpp::identity::identity_public_key::v0::IdentityPublicKeyV0;
        use dpp::state_transition::identity_credit_withdrawal_transition::accessors::IdentityCreditWithdrawalTransitionAccessorsV0;
        let version = crate::network::version_known(evolite_api::Network::Testnet);
        let private = dpp::secp256k1::SecretKey::from_secret_bytes([0x21; 32]).unwrap();
        let public = dashcore::PublicKey::new(private.public_key());
        let hash = public.pubkey_hash();
        let registered = dashcore::ScriptBuf::new_p2pkh(&hash);
        let template = IdentityPublicKeyV0 {
            id: 7,
            purpose: Purpose::TRANSFER,
            security_level: dpp::identity::SecurityLevel::CRITICAL,
            contract_bounds: None,
            key_type: KeyType::ECDSA_HASH160,
            read_only: true,
            data: hash.to_byte_array().to_vec().into(),
            disabled_at: None,
        };
        let identity = test_identity(template.clone().into());
        let (key, _) = payout_key(&identity, registered.as_bytes()).unwrap();
        let mut signer = crate::key_signer::KeySigner::default();
        signer.add_identity_public_keys([(key.clone(), [0x21; 32])]);
        let destination =
            dashcore::ScriptBuf::new_p2pkh(&dashcore::PubkeyHash::from_byte_array([19; 20]));
        let mut signed = sign_withdrawal(
            &identity,
            key,
            signer,
            destination.clone(),
            100_000_000_000,
            31,
            version,
        )
        .await
        .unwrap();
        assert_eq!(signed.attempt.owner, identity.id());
        assert_eq!(signed.attempt.nonce, 31);
        assert_eq!(signed.attempt.amount, 100_000_000_000);
        assert_eq!(signed.attempt.script, destination.as_bytes());
        assert_eq!(signed.transition.signature_public_key_id(), Some(7));
        assert_eq!(
            signed.attempt.hash,
            signed.transition.transaction_id().unwrap()
        );
        let bls = dpp::bls::native_bls::NativeBlsModule;
        signed
            .transition
            .verify_identity_signed_signature(key, &bls, version)
            .unwrap();
        let StateTransition::IdentityCreditWithdrawal(st) = &mut signed.transition else {
            panic!("expected withdrawal");
        };
        st.set_output_script(Some(CoreScript::new(registered.clone())));
        assert!(
            signed
                .transition
                .verify_identity_signed_signature(key, &bls, version)
                .is_err()
        );

        assert!(matches!(
            payout_key(&identity, destination.as_bytes()),
            Err(RewardWithdrawalError::MissingPayoutKey)
        ));
        let p2sh = dashcore::ScriptBuf::new_p2sh(&registered.script_hash());
        assert!(matches!(
            payout_key(&identity, p2sh.as_bytes()),
            Err(RewardWithdrawalError::UnverifiedPayout)
        ));
        for unavailable in [
            IdentityPublicKeyV0 {
                purpose: Purpose::OWNER,
                ..template.clone()
            },
            IdentityPublicKeyV0 {
                disabled_at: Some(1),
                ..template
            },
        ] {
            let identity = test_identity(unavailable.into());
            assert!(matches!(
                payout_key(&identity, registered.as_bytes()),
                Err(RewardWithdrawalError::MissingPayoutKey)
            ));
        }
    }

    #[test]
    fn reward_withdrawal_limits_follow_the_active_protocol() {
        let version = crate::network::version_known(evolite_api::Network::Testnet);
        let floor = min_withdrawal_amount_with_core_fee(MIN_CORE_FEE_PER_BYTE, version);
        let first = floor.next_multiple_of(1000);
        let reserve = version
            .fee_version
            .state_transition_min_fees
            .credit_withdrawal;
        assert_eq!(check_amount(first, first + reserve, version), Ok(()));
        assert_eq!(
            check_amount(first, first + reserve - 1, version),
            Err(RewardWithdrawalError::InsufficientBalance)
        );
        assert_eq!(
            check_amount(first - 1000, first, version),
            Err(RewardWithdrawalError::InvalidAmount)
        );
        assert_eq!(
            check_amount(first + 1, first + 1000, version),
            Err(RewardWithdrawalError::InvalidAmount)
        );
        assert_eq!(
            check_amount(first, first - 1, version),
            Err(RewardWithdrawalError::InsufficientBalance)
        );
        assert_eq!(
            check_amount(
                version.system_limits.max_withdrawal_amount + 1000,
                u64::MAX,
                version
            ),
            Err(RewardWithdrawalError::InvalidAmount)
        );
    }

    #[test]
    fn stored_reward_owners_survive_reopening_without_crossing_wallets() {
        let paths =
            super::super::super::addresses::tests::store_paths("reward-wallet-binding", true);
        std::fs::create_dir_all(paths.store.parent().unwrap()).unwrap();
        let owner = Identifier::new([2; 32]);
        let db = open_receipts(&paths.store).unwrap();
        bind_reward_owner(&db, &[3; 32], owner).unwrap();
        drop(db);
        let db = open_receipts(&paths.store).unwrap();
        let script =
            dashcore::ScriptBuf::new_p2pkh(&dashcore::PubkeyHash::from_byte_array([3; 20]));
        let request = RewardAttempt {
            owner,
            hash: [1; 32],
            nonce: 6,
            amount: 2_000_000,
            balance_before: None,
            script: script.to_bytes(),
        };
        request.reserve(&db, 0).unwrap();
        drop(db);
        let db = open_receipts(&paths.store).unwrap();
        let history = Chain::recorded_for_wallet(&db, &[3; 32], &[]).unwrap();
        assert_eq!(history.len(), 1);
        let receipt = &history[0];
        assert_eq!(receipt.amount, 2000);
        assert!(receipt.status.is_none());
        assert_eq!(
            receipt.to,
            dashcore::Address::from_script(&script, crate::network::dash())
                .unwrap()
                .to_string()
        );
        assert!(
            Chain::recorded_for_wallet(&db, &[4; 32], &[])
                .unwrap()
                .is_empty()
        );
        assert!(reward_owner_bound(&db, &[3; 32], owner).unwrap());
        assert!(!reward_owner_bound(&db, &[4; 32], owner).unwrap());
        assert!(!reward_owner_bound(&db, &[3; 32], Identifier::new([5; 32])).unwrap());
    }

    #[test]
    fn reward_withdrawal_reservation_survives_restart_and_serializes_writers() {
        let dir = super::super::super::addresses::tests::store_paths("reward-reservation", true);
        std::fs::create_dir_all(dir.store.parent().unwrap()).unwrap();
        let owner = Identifier::new([2; 32]);
        let first = RewardAttempt {
            owner,
            hash: [1; 32],
            nonce: 6,
            amount: 2_000_000,
            balance_before: Some(5_000_000),
            script: dashcore::ScriptBuf::new_p2pkh(&dashcore::PubkeyHash::from_byte_array([3; 20]))
                .to_bytes(),
        };
        let next = RewardAttempt {
            hash: [2; 32],
            nonce: 7,
            ..first.clone()
        };
        first
            .reserve(&open_receipts(&dir.store).unwrap(), 0)
            .unwrap();
        let reopened = open_receipts(&dir.store).unwrap();
        let rows = RewardAttempt::history(&reopened, owner).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(
            rows[0]
                .1
                .to
                .parse::<dashcore::Address<dashcore::address::NetworkUnchecked>>()
                .unwrap()
                .require_network(crate::network::dash())
                .unwrap()
                .script_pubkey()
                .as_bytes(),
            first.script.as_slice()
        );
        assert!(RewardAttempt::pending(&reopened, owner).unwrap().as_ref() == Some(&first));
        assert_eq!(
            next.reserve(&open_receipts(&dir.store).unwrap(), 0),
            Err(RewardWithdrawalError::AlreadyPending)
        );
        first
            .mark_proved(&reopened, crate::journal::WithdrawalStatus::Queued, 20)
            .unwrap();
        assert!(RewardAttempt::pending(&reopened, owner).unwrap().is_none());
        assert_eq!(
            next.reserve(&reopened, 0),
            Err(RewardWithdrawalError::AlreadyPending)
        );
        next.reserve(
            &reopened,
            RewardAttempt::last_request(&reopened, owner).unwrap(),
        )
        .unwrap();
        first
            .mark_proved(&reopened, crate::journal::WithdrawalStatus::Complete, 21)
            .unwrap();
        assert!(RewardAttempt::pending(&reopened, owner).unwrap().as_ref() == Some(&next));
        next.mark_proved(&reopened, crate::journal::WithdrawalStatus::Failed, 23)
            .unwrap();
        next.mark_proved(&reopened, crate::journal::WithdrawalStatus::Queued, 20)
            .unwrap();
        assert_eq!(
            next.saved_outcome(&reopened).unwrap(),
            RewardWithdrawalOutcome::Submitted(crate::journal::WithdrawalStatus::Failed)
        );
    }

    use crate::journal::WithdrawalStatus;
    use dpp::platform_value::string_encoding::Encoding;
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

    #[test]
    fn reward_withdrawal_gate_is_testnet_only() {
        assert!(!on(
            Feature::MasternodeWithdraw,
            evolite_api::Network::Mainnet
        ));
        assert!(on(
            Feature::MasternodeWithdraw,
            evolite_api::Network::Testnet
        ));
    }

    fn stored(
        tx: dashcore::Transaction,
    ) -> key_wallet::managed_account::transaction_record::TransactionRecord {
        use key_wallet::managed_account::transaction_record::TransactionDirection;
        use key_wallet::transaction_checking::transaction_router::TransactionType;
        use key_wallet::transaction_checking::{BlockInfo, TransactionContext};
        key_wallet::managed_account::transaction_record::TransactionRecord::new(
            tx,
            key_wallet::account::AccountType::ProviderOwnerKeys,
            TransactionContext::InBlock(BlockInfo::new(
                100,
                dashcore::BlockHash::from_byte_array([0; 32]),
                1_700_000_000,
            )),
            TransactionType::Standard,
            TransactionDirection::Outgoing,
            Vec::new(),
            Vec::new(),
            0,
        )
    }

    const AMOUNT: u64 = 100_000_000_000;
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Retry {
        None,
        NoDeadline,
        Expired,
        NoTip,
        Stalled,
        NewTip,
    }

    struct Offline {
        path: std::path::PathBuf,
        identity: Identity,
        proved: Result<bool, Failure>,
        height: u64,
        script: dashcore::ScriptBuf,
        listing: Result<bool, Failure>,
        balance_after_listing: Option<u64>,
        status: Result<Receipt, String>,
        nonce: Result<u64, Failure>,
        anchors: AtomicUsize,
        change_at: usize,
        proofs: AtomicUsize,
        reads: AtomicUsize,
        broadcasts: AtomicUsize,
        retry: Retry,
        waits: AtomicUsize,
    }
    #[async_trait::async_trait]
    impl RewardBackend for Offline {
        type Sdk = ();
        async fn acquire(&self, _: &Chain) -> Result<(), Failure> {
            Ok(())
        }
        fn version<'a>(&self, _: &'a ()) -> &'a PlatformVersion {
            crate::network::version_known(evolite_api::Network::Testnet)
        }
        async fn identity(
            &self,
            _: &(),
            owner: Identifier,
        ) -> Result<(Option<Identity>, u64, u32), Failure> {
            use dpp::identity::accessors::IdentitySettersV0;
            assert_eq!(owner, self.identity.id());
            let previous = self.proofs.fetch_add(1, Relaxed);
            let mut identity = self.identity.clone();
            if previous == 1
                && let Some(balance) = self.balance_after_listing
            {
                identity.set_balance(balance);
            }
            Ok((
                self.proved?.then_some(identity),
                self.height,
                if self.retry == Retry::NewTip && self.anchors.load(Relaxed) > 0 {
                    12
                } else {
                    11
                },
            ))
        }
        async fn nonce(&self, _: &(), owner: Identifier) -> Result<u64, Failure> {
            assert_eq!(owner, self.identity.id());
            self.nonce
        }
        async fn anchor(
            &self,
            _: &Chain,
            _: &PlatformWallet,
            height: u32,
        ) -> Result<dashcore::BlockHash, Failure> {
            let changed = self.anchors.fetch_add(1, Relaxed) >= self.change_at;
            Ok(dashcore::BlockHash::from_byte_array(
                [if changed { 99 } else { height as u8 }; 32],
            ))
        }
        async fn payout(
            &self,
            chain: &Chain,
            _: &(),
            network: dashcore::Network,
            tip: (dashcore::Txid, dashcore::BlockHash),
            height: u32,
            retry: bool,
        ) -> Result<dashcore::ScriptBuf, Failure> {
            assert_eq!(
                tip.0.to_string(),
                self.identity.id().to_string(Encoding::Hex)
            );
            if self.retry != Retry::None && height == 11 {
                if self.retry != Retry::NoDeadline {
                    let deadline = match self.retry {
                        Retry::Expired => Some(std::time::Instant::now()),
                        // Only part of the original scan budget remains.
                        Retry::Stalled => Some(
                            (tokio::time::Instant::now() + std::time::Duration::from_secs(3))
                                .into_std(),
                        ),
                        _ => None,
                    };
                    chain
                        .reward_payout_cache
                        .lock()
                        .await
                        .record_transient(network, tip.0, height, deadline);
                }
                return Err(Failure::Unavailable);
            }
            if height == 12 {
                assert!(!retry);
            }
            Ok(self.script.clone())
        }
        async fn refresh(&self, path: &Path, _: &(), owner: Identifier) -> Result<bool, Failure> {
            assert_eq!(path, self.path);
            assert_eq!(owner, self.identity.id());
            self.listing
        }
        async fn wait_new_tip(&self, _: &Chain, previous: u32) -> Option<()> {
            assert_eq!(previous, 11);
            self.waits.fetch_add(1, Relaxed);
            match self.retry {
                Retry::NewTip => Some(()),
                Retry::NoTip => None,
                Retry::Stalled => std::future::pending().await,
                _ => panic!("no wait without a live retry deadline"),
            }
        }
        async fn broadcast(&self, _: &(), transition: StateTransition) -> Result<(), Failure> {
            let db = open_receipts(&self.path)?;
            let owner = self.identity.id();
            let pending =
                RewardAttempt::pending(&db, owner)?.expect("reserve committed before transport");
            assert_eq!(pending.hash, transition.transaction_id().unwrap());
            assert_eq!((pending.amount, pending.nonce), (AMOUNT, 31));
            assert_eq!(self.broadcasts.fetch_add(1, Relaxed), 0);
            Err(Failure::Unavailable)
        }
        async fn status(&self, _: &Chain, attempt: &RewardAttempt) -> Result<Receipt, String> {
            assert_eq!(attempt.owner, self.identity.id());
            self.reads.fetch_add(1, Relaxed);
            self.status.clone()
        }
    }

    struct Case {
        chain: Chain,
        wallet: Arc<PlatformWallet>,
        keys: key_wallet::Wallet,
        backend: Offline,
        owner: Identifier,
        vault: String,
        voting_hash: [u8; 20],
        destination: String,
        destination_script: dashcore::ScriptBuf,
    }
    impl Case {
        async fn new(name: &str) -> Self {
            use dashcore::transaction::special_transaction::provider_registration::ProviderMasternodeType;
            use dpp::identity::identity_public_key::v0::IdentityPublicKeyV0;
            let paths = super::super::super::addresses::tests::store_paths(name, true);
            let chain = Chain::default();
            chain.open_store_only(&paths).await.unwrap();
            let seed = [39; 64];
            let (id, wallet) = chain.open_wallet(&seed, 0).await.unwrap();
            let keys = crate::keys_from(&seed).unwrap();
            let vault = Identifier::new(id).to_string(Encoding::Hex);
            let payout = chain.own_change_address(&wallet).await.unwrap();
            let script = payout
                .parse::<dashcore::Address<dashcore::address::NetworkUnchecked>>()
                .unwrap()
                .require_network(wallet.network())
                .unwrap()
                .script_pubkey();
            let hash = super::super::key_hash(script.as_bytes()).unwrap();
            let destination_script =
                dashcore::ScriptBuf::new_p2pkh(&dashcore::PubkeyHash::from_byte_array([19; 20]));
            assert_ne!(destination_script, script);
            let destination = dashcore::Address::from_script(&destination_script, wallet.network())
                .unwrap()
                .to_string();
            let tx = super::super::tests::registration(|p| {
                p.masternode_type = ProviderMasternodeType::HighPerformance;
                p.masternode_mode = 0;
            });
            let Some(dashcore::transaction::TransactionPayload::ProviderRegistrationPayloadType(
                reg,
            )) = &tx.special_transaction_payload
            else {
                panic!("expected registration")
            };
            let voting_hash = reg.voting_key_hash.to_byte_array();
            let owner = Identifier::from_string(&tx.txid().to_string(), Encoding::Hex).unwrap();
            chain.set_stored_history(Arc::new(vec![stored(tx)]));
            let key = IdentityPublicKeyV0 {
                id: 7,
                purpose: Purpose::TRANSFER,
                security_level: dpp::identity::SecurityLevel::CRITICAL,
                contract_bounds: None,
                key_type: KeyType::ECDSA_HASH160,
                read_only: true,
                data: hash.to_vec().into(),
                disabled_at: None,
            };
            let identity = Identity::V0(dpp::identity::v0::IdentityV0 {
                id: owner,
                public_keys: [(7, key.into())].into(),
                balance: 250_000_000_000,
                revision: 1,
            });
            let backend = Offline {
                path: paths.core_node.with_file_name("rewards.db"),
                identity,
                proved: Ok(true),
                height: 100,
                script,
                listing: Ok(false),
                balance_after_listing: None,
                status: Ok(None),
                nonce: Ok(31),
                anchors: Default::default(),
                change_at: usize::MAX,
                proofs: Default::default(),
                reads: Default::default(),
                broadcasts: Default::default(),
                retry: Retry::None,
                waits: Default::default(),
            };
            Self {
                chain,
                wallet,
                keys,
                backend,
                owner,
                vault,
                voting_hash,
                destination,
                destination_script,
            }
        }
        fn ready(&self) {
            self.chain.set_status(|s| {
                s.masternodes = Some(crate::sync::Stage {
                    height: 11,
                    target: 11,
                    done: true,
                })
            });
        }
        async fn read(&self) -> Result<evolite_api::MasternodeRewards, Failure> {
            self.chain
                .masternode_rewards_with(
                    &self.backend,
                    &self.backend.path,
                    self.wallet.clone(),
                    self.owner,
                    true,
                    &Default::default(),
                    &self.vault,
                )
                .await
        }
        async fn review(&self) -> evolite_api::RewardReview {
            let read = self.read().await.unwrap();
            let evolite_api::RewardAccess::Ready(review) = read.access else {
                panic!("expected a verified payout")
            };
            review
        }
        async fn prepare(
            &self,
            amount: u64,
            review: Option<evolite_api::RewardReview>,
        ) -> Result<PreparedRewardWithdrawal, Failure> {
            self.chain
                .prepare_reward_withdrawal(
                    &self.backend,
                    &self.backend.path,
                    self.wallet.clone(),
                    &self.keys,
                    self.owner,
                    amount,
                    &self.destination,
                    review,
                )
                .await
        }
        async fn withdraw(
            &self,
            review: evolite_api::RewardReview,
        ) -> Result<([u8; 32], RewardWithdrawalOutcome), Failure> {
            self.chain
                .withdraw_rewards_with(
                    &self.backend,
                    &self.backend.path,
                    self.wallet.clone(),
                    &self.keys,
                    self.owner,
                    AMOUNT,
                    &self.destination,
                    Some(review),
                )
                .await
        }
        async fn finish(self) {
            let root = self.backend.path.parent().unwrap().to_owned();
            drop(self.wallet);
            self.chain.stop().await;
            drop(self.chain);
            let _ = std::fs::remove_dir_all(root);
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn reward_identity_requires_authorization_and_a_fresh_proof() {
        let mut case = Case::new("reward-proof-floor").await;
        let empty = Chain::default();
        let wallet = &case.wallet;
        let path = &case.backend.path;
        let owner = case.owner;
        assert_eq!(
            core_payout::current_anchor(&empty, wallet, 11).await,
            Err(Failure::Unavailable)
        );
        assert_eq!(
            empty
                .masternode_rewards(
                    path,
                    wallet.clone(),
                    owner,
                    false,
                    &Default::default(),
                    "other"
                )
                .await,
            Err(Failure::Persistence)
        );
        assert_eq!(
            empty
                .masternode_rewards(
                    path,
                    wallet.clone(),
                    owner,
                    false,
                    &Default::default(),
                    &case.vault
                )
                .await,
            Err(Failure::Unavailable)
        );
        assert_eq!(
            empty
                .withdraw_rewards(
                    path,
                    wallet.clone(),
                    &case.keys,
                    owner,
                    AMOUNT,
                    "invalid",
                    None
                )
                .await,
            Err(Failure::InvalidDestination)
        );
        assert_eq!(
            empty
                .withdraw_rewards(
                    path,
                    wallet.clone(),
                    &case.keys,
                    owner,
                    AMOUNT,
                    &case.destination,
                    None
                )
                .await,
            Err(Failure::Unavailable)
        );
        assert_eq!(case.read().await, Err(Failure::Unavailable));
        case.ready();
        let b = &mut case.backend;
        async fn proof(b: &Offline) -> Result<(Identity, u32), Failure> {
            Chain::proved_reward_balance(b, &(), &b.path, b.identity.id()).await
        }
        let (identity, core_height) = proof(b).await.unwrap();
        assert_eq!((identity.id(), core_height), (owner, 11));
        b.proved = Ok(false);
        assert!(matches!(proof(b).await, Err(Failure::Unavailable)));
        b.proved = Err(Failure::Unavailable);
        assert!(matches!(proof(b).await, Err(Failure::Unavailable)));
        b.proved = Ok(true);
        assert!(matches!(
            Chain::proved_reward_balance(b, &(), b.path.parent().unwrap(), owner).await,
            Err(Failure::Persistence)
        ));
        let db = open_receipts(&b.path).unwrap();
        let row = RewardAttempt {
            owner,
            nonce: 11,
            amount: AMOUNT,
            balance_before: None,
            script: b.script.to_bytes(),
            hash: [2; 32],
        };
        row.reserve(&db, 0).unwrap();
        row.mark_proved(&db, WithdrawalStatus::Complete, 101)
            .unwrap();
        assert!(matches!(proof(b).await, Err(Failure::Unavailable)));
        b.height = 101;
        assert_eq!(proof(b).await.unwrap().0.balance(), 250_000_000_000);
        case.chain.set_stored_history(Arc::new(vec![]));
        let before = b.proofs.load(Relaxed);
        assert_eq!(case.read().await, Err(Failure::UnverifiedPayout));
        assert_eq!(case.backend.proofs.load(Relaxed), before);
        bind_reward_owner(&db, &wallet.wallet_id(), owner).unwrap();
        let read = case.read().await.unwrap();
        assert_eq!(read.access, evolite_api::RewardAccess::MissingKey);
        assert!(!read.history_complete);
        assert_eq!(read.history.len(), 1);
        drop(db);
        case.finish().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn reward_voting_only_proves_balance_without_binding_or_reading_owner_history() {
        let mut case = Case::new("reward-voting-only").await;
        case.ready();
        let typed = [case.voting_hash].into();
        // A refresh would fail the read. The pending row must also stay private.
        case.backend.listing = Err(Failure::Persistence);
        let b = &case.backend;
        let db = open_receipts(&b.path).unwrap();
        let other = RewardAttempt {
            owner: case.owner,
            nonce: 42,
            amount: AMOUNT,
            balance_before: None,
            script: case.destination_script.to_bytes(),
            hash: [24; 32],
        };
        other.reserve(&db, 0).unwrap();
        bind_reward_owner(&db, &[88; 32], case.owner).unwrap();
        let state = case
            .chain
            .reward_identity(b, &(), &b.path, &case.wallet, case.owner, &typed)
            .await
            .unwrap();
        assert!(!state.known_node);
        assert_eq!(state.identity.balance(), b.identity.balance());
        let read = case
            .chain
            .masternode_rewards_with(
                b,
                &b.path,
                case.wallet.clone(),
                case.owner,
                false,
                &typed,
                &case.vault,
            )
            .await
            .unwrap();
        assert_eq!(read.balance_credits, b.identity.balance());
        assert_eq!(read.access, evolite_api::RewardAccess::MissingKey);
        assert!(read.history.is_empty() && !read.pending && !read.history_complete);
        assert!(!reward_owner_bound(&db, &case.wallet.wallet_id(), case.owner).unwrap());
        assert!(reward_owner_bound(&db, &[88; 32], case.owner).unwrap());
        assert_eq!(b.proofs.load(Relaxed), 2);
        assert_eq!(b.reads.load(Relaxed), 0);
        assert_eq!(b.anchors.load(Relaxed), 0);
        assert_eq!(b.broadcasts.load(Relaxed), 0);
        drop(db);
        case.finish().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn reward_review_stops_without_a_deadline_or_when_the_tip_wait_times_out() {
        let mut case = Case::new("reward-retry-deadlines").await;
        case.ready();
        let state = case
            .chain
            .reward_identity(
                &case.backend,
                &(),
                &case.backend.path,
                &case.wallet,
                case.owner,
                &Default::default(),
            )
            .await
            .unwrap();
        assert!(state.known_node);
        // SDK shutdown needs the outer multi-thread runtime. Only the offline
        // retry loop uses a paused clock, which Tokio supports on one thread.
        tokio::task::block_in_place(|| {
            tokio::runtime::Builder::new_current_thread()
                .enable_time()
                .start_paused(true)
                .build()
                .unwrap()
                .block_on(check_retry_deadlines(&mut case, state));
        });
        case.finish().await;
    }

    async fn check_retry_deadlines(case: &mut Case, mut state: RewardIdentity) {
        use tokio::time::{Duration, Instant, timeout};
        for retry in [Retry::NoDeadline, Retry::Expired, Retry::Stalled] {
            case.backend.retry = retry;
            let b = &case.backend;
            let started = Instant::now();
            let result = timeout(
                Duration::from_secs(30),
                case.chain
                    .review_for_read(b, &(), &b.path, case.wallet.clone(), &mut state, false),
            )
            .await
            .expect("the original scan deadline must bound the wait");
            assert!(result.is_none());
            if retry == Retry::Stalled {
                assert_eq!(b.waits.load(Relaxed), 1);
                assert!(
                    (Duration::from_secs(3)..Duration::from_secs(4)).contains(&started.elapsed())
                );
            } else {
                assert_eq!(b.waits.load(Relaxed), 0);
                assert_eq!(started.elapsed(), Duration::ZERO);
            }
            assert_eq!(b.proofs.load(Relaxed), 1);
            assert_eq!(state.core_height, 11);
            assert_eq!(b.broadcasts.load(Relaxed), 0);
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn reward_read_reproves_after_listing_and_only_retries_at_a_new_tip() {
        let mut case = Case::new("reward-listing").await;
        case.ready();
        let script = case.backend.script.clone();
        let path = Chain::reward_path(case.wallet.clone(), script.to_bytes())
            .await
            .unwrap();
        let key = case.keys.derive_private_key(&path).unwrap();
        let public = dashcore::PublicKey::new(key.public_key());
        assert_eq!(
            script,
            dashcore::ScriptBuf::new_p2pkh(&public.pubkey_hash())
        );
        assert!(matches!(
            Chain::reward_path(case.wallet.clone(), super::super::p2pkh_of(&[19; 20])).await,
            Err(Failure::MissingPayoutKey)
        ));
        case.backend.listing = Ok(true);
        let updated_balance = 45_000_000_000;
        case.backend.balance_after_listing = Some(updated_balance);
        let read = case.read().await.unwrap();
        assert_eq!(case.backend.proofs.load(Relaxed), 2);
        assert!(read.history_complete && !read.pending && read.history.is_empty());
        let version = case.backend.version(&());
        assert_ne!(updated_balance, case.backend.identity.balance());
        assert_eq!(read.balance_credits, updated_balance);
        let evolite_api::RewardAccess::Ready(review) = read.access else {
            panic!("expected review after the second proof")
        };
        assert_eq!(review.balance_credits, updated_balance);
        assert_eq!(
            read.core_fee_duffs,
            (dpp::withdrawal::core_fee_in_credits(MIN_CORE_FEE_PER_BYTE).unwrap() / 1000) as i64
        );
        assert_eq!(
            read.minimum_duffs,
            min_withdrawal_amount_with_core_fee(MIN_CORE_FEE_PER_BYTE, version).div_ceil(1000)
                as i64
        );
        assert_eq!(
            read.maximum_duffs,
            ((updated_balance
                - version
                    .fee_version
                    .state_transition_min_fees
                    .credit_withdrawal)
                .min(version.system_limits.max_withdrawal_amount)
                / 1000) as i64
        );
        case.backend.listing = Err(Failure::Persistence);
        assert_eq!(case.read().await, Err(Failure::Persistence));
        case.backend.listing = Err(Failure::Unavailable);
        case.backend.script = dashcore::ScriptBuf::new();
        let read = case.read().await.unwrap();
        assert!(!read.history_complete);
        assert_eq!(read.access, evolite_api::RewardAccess::UnverifiedPayout);
        case.backend.script = script;
        case.backend.retry = Retry::NoTip;
        case.backend.anchors.store(0, Relaxed);
        let before = case.backend.proofs.load(Relaxed);
        assert_eq!(
            case.read().await.unwrap().access,
            evolite_api::RewardAccess::UnverifiedPayout
        );
        assert_eq!(case.backend.waits.load(Relaxed), 1);
        assert_eq!(case.backend.proofs.load(Relaxed), before + 1);
        case.backend.anchors.store(0, Relaxed);
        case.backend.retry = Retry::NewTip;
        let before = case.backend.proofs.load(Relaxed);
        let review = case.review().await;
        assert_eq!(review.core_height, 12);
        assert_eq!(review.block_hash, [12; 32]);
        assert_eq!(case.backend.waits.load(Relaxed), 2);
        assert_eq!(case.backend.proofs.load(Relaxed), before + 2);
        assert_eq!(case.backend.broadcasts.load(Relaxed), 0);
        case.finish().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn reward_prepare_checks_consent_key_balance_and_final_anchor_before_signing() {
        use dpp::state_transition::identity_credit_withdrawal_transition::accessors::IdentityCreditWithdrawalTransitionAccessorsV0;
        let mut case = Case::new("reward-prepare").await;
        case.ready();
        let review = case.review().await;
        let signed = case.prepare(AMOUNT, Some(review)).await.unwrap();
        assert_eq!(signed.attempt.owner, case.owner);
        assert_eq!(signed.attempt.nonce, 31);
        assert_eq!(signed.attempt.amount, AMOUNT);
        assert_eq!(signed.attempt.balance_before, Some(review.balance_credits));
        assert_eq!(
            review.payout_hash,
            super::super::key_hash(case.backend.script.as_bytes()).unwrap()
        );
        assert_eq!(review.transfer_key_id, 7);
        let StateTransition::IdentityCreditWithdrawal(transition) = &signed.transition else {
            panic!("expected withdrawal")
        };
        assert_eq!(
            transition.output_script().unwrap().as_bytes(),
            case.destination_script.as_bytes()
        );
        assert_eq!(signed.attempt.script, case.destination_script.as_bytes());
        assert_eq!(
            signed.attempt.hash,
            signed.transition.transaction_id().unwrap()
        );
        let key = case.backend.identity.public_keys().get(&7).unwrap();
        signed
            .transition
            .verify_identity_signed_signature(
                key,
                &dpp::bls::native_bls::NativeBlsModule,
                case.backend.version(&()),
            )
            .unwrap();
        assert!(matches!(
            sign_withdrawal(
                &case.backend.identity,
                key,
                Default::default(),
                case.backend.script.clone(),
                AMOUNT,
                31,
                case.backend.version(&())
            )
            .await,
            Err(Failure::SignatureFailed)
        ));
        for (amount, approved, why) in [
            (AMOUNT, None, Failure::UnverifiedPayout),
            (
                AMOUNT,
                Some(evolite_api::RewardReview {
                    transfer_key_id: 8,
                    ..review
                }),
                Failure::UnverifiedPayout,
            ),
            (AMOUNT + 1, Some(review), Failure::InvalidAmount),
            (
                review.balance_credits,
                Some(review),
                Failure::InsufficientBalance,
            ),
        ] {
            assert_eq!(case.prepare(amount, approved).await.err(), Some(why));
        }
        case.backend.nonce = Err(Failure::Unavailable);
        assert_eq!(
            case.prepare(AMOUNT, Some(review)).await.err(),
            Some(Failure::Unavailable)
        );
        case.backend.nonce = Ok(31);
        case.backend.change_at = case.backend.anchors.load(Relaxed) + 2;
        assert_eq!(
            case.prepare(AMOUNT, Some(review)).await.err(),
            Some(Failure::UnverifiedPayout)
        );
        case.backend.change_at = usize::MAX;
        case.keys = crate::keys_from(&[44; 64]).unwrap();
        assert_eq!(
            case.prepare(AMOUNT, Some(review)).await.err(),
            Some(Failure::MissingPayoutKey)
        );
        assert_eq!(case.backend.broadcasts.load(Relaxed), 0);
        case.finish().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn reward_reserve_precedes_transport_and_receipts_are_rechecked_without_resending() {
        let mut case = Case::new("reward-reserve").await;
        case.ready();
        let review = case.review().await;
        assert_eq!(case.backend.reads.load(Relaxed), 0);
        let id =
            identity_withdrawal_document_id(case.owner, 31, case.destination_script.as_bytes())
                .into_buffer();
        assert_eq!(
            case.withdraw(review).await,
            Ok((id, RewardWithdrawalOutcome::Unclear))
        );
        assert_eq!(case.backend.reads.load(Relaxed), 1);
        let db = open_receipts(&case.backend.path).unwrap();
        let pending = RewardAttempt::pending(&db, case.owner).unwrap().unwrap();
        assert_eq!(pending.script, case.destination_script.as_bytes());
        assert!(reward_owner_bound(&db, &case.wallet.wallet_id(), case.owner).unwrap());
        assert_eq!(case.withdraw(review).await, Err(Failure::AlreadyPending));
        assert_eq!(
            case.chain
                .withdraw_rewards(
                    &case.backend.path,
                    case.wallet.clone(),
                    &case.keys,
                    case.owner,
                    0,
                    "invalid",
                    None
                )
                .await,
            Err(Failure::AlreadyPending)
        );
        case.backend.status = Err("offline".into());
        let read = case.read().await.unwrap();
        assert!(read.pending);
        assert_eq!(read.history.len(), 1);
        assert_eq!(read.history[0].document_id, id);
        assert_eq!(read.history[0].amount, (AMOUNT / 1000) as i64);
        assert_eq!(read.history[0].to, case.destination);
        assert_eq!(case.backend.reads.load(Relaxed), 2);
        case.backend.status = Ok(Some((WithdrawalStatus::Complete, 99)));
        let b = &case.backend;
        case.chain
            .recheck_recorded(b, &b.path, case.owner)
            .await
            .unwrap();
        assert_eq!(b.reads.load(Relaxed), 2);
        db.execute(
            "UPDATE reward_receipt_reads SET started=unixepoch()-120",
            [],
        )
        .unwrap();
        case.chain
            .recheck_recorded(b, &b.path, case.owner)
            .await
            .unwrap();
        case.chain
            .recheck_recorded(b, &b.path, case.owner)
            .await
            .unwrap();
        assert_eq!(b.reads.load(Relaxed), 3);
        assert_eq!(
            pending.saved_outcome(&db).unwrap(),
            RewardWithdrawalOutcome::Submitted(WithdrawalStatus::Complete)
        );
        let history = case
            .chain
            .reward_history(&b.path, case.owner, &case.wallet)
            .await
            .unwrap();
        assert_eq!(
            history[0].status,
            Some(evolite_api::WithdrawalState::Complete)
        );
        assert_eq!(
            case.chain
                .check_reward_receipt(b, b.path.parent().unwrap(), &pending)
                .await,
            Ok(RewardWithdrawalOutcome::Unclear)
        );
        assert_eq!(b.broadcasts.load(Relaxed), 1);
        drop(db);
        case.finish().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn reward_history_merges_matching_documents_once_and_preserves_local_time() {
        use evolite_api::WithdrawalState;
        let case = Case::new("reward-merged-history").await;
        let b = &case.backend;
        let db = open_receipts(&b.path).unwrap();
        let local = RewardAttempt {
            owner: case.owner,
            nonce: 31,
            amount: AMOUNT,
            balance_before: Some(b.identity.balance()),
            script: case.destination_script.to_bytes(),
            hash: [33; 32],
        };
        local.reserve(&db, 0).unwrap();
        db.execute(
            "UPDATE reward_withdrawals SET created_at=100 WHERE tx_hash=?1",
            [local.hash.as_slice()],
        )
        .unwrap();
        let matched = identity_withdrawal_document_id(case.owner, 31, &local.script);
        let separate = identity_withdrawal_document_id(case.owner, 32, b.script.as_bytes());
        // The restored copy is newer than both payments. The merged row keeps
        // the original local timestamp and takes its status and net from proof.
        for (id, amount, script, at, status) in [
            (matched, AMOUNT, local.script.as_slice(), 300, 3),
            (separate, AMOUNT / 2, b.script.as_bytes(), 200, 2),
        ] {
            let amount = sql_integer(amount).expect("fixture amount fits a SQLite INTEGER");
            db.execute(
                "INSERT INTO reward_documents(id, owner, amount, script, created_at, status, proved_height, core_fee)
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6, 99, 190000)",
                rusqlite::params![id.as_slice(), case.owner.as_slice(), amount, script, at, status],
            ).unwrap();
        }
        let history = case
            .chain
            .reward_history(&b.path, case.owner, &case.wallet)
            .await
            .unwrap();
        assert_eq!(history.len(), 2);
        let newer = &history[0];
        assert_eq!((newer.document_id, newer.at), (separate.to_buffer(), 200));
        assert_eq!(
            newer.to,
            dashcore::Address::from_script(&b.script, case.wallet.network())
                .unwrap()
                .to_string()
        );
        assert_eq!(newer.status, Some(WithdrawalState::Broadcasted));
        assert_eq!(newer.amount, (AMOUNT / 2000) as i64);
        assert_eq!(newer.net_duffs, Some(newer.amount - 190));
        let older = &history[1];
        assert_eq!((older.document_id, older.at), (matched.to_buffer(), 100));
        assert_eq!(older.to, case.destination);
        assert_eq!(older.amount, (AMOUNT / 1000) as i64);
        assert_eq!(older.status, Some(WithdrawalState::Complete));
        assert_eq!(older.net_duffs, Some(older.amount - 190));
        assert_eq!(older.fee_credits, None);
        assert_eq!(
            local.saved_outcome(&db).unwrap(),
            RewardWithdrawalOutcome::Submitted(WithdrawalStatus::Complete)
        );
        drop(db);
        assert_eq!(
            case.chain
                .reward_history(&b.path, case.owner, &case.wallet)
                .await
                .unwrap(),
            history
        );
        assert_eq!(b.reads.load(Relaxed), 0);
        assert_eq!(b.broadcasts.load(Relaxed), 0);
        case.finish().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn reward_proved_status_wins_even_after_a_transport_error() {
        let mut case = Case::new("reward-submitted").await;
        case.ready();
        let review = case.review().await;
        case.backend.status = Ok(Some((WithdrawalStatus::Queued, 98)));
        let (_, outcome) = case.withdraw(review).await.unwrap();
        assert_eq!(
            outcome,
            RewardWithdrawalOutcome::Submitted(WithdrawalStatus::Queued)
        );
        assert_eq!(case.backend.broadcasts.load(Relaxed), 1);
        assert_eq!(case.backend.reads.load(Relaxed), 1);
        case.finish().await;
    }
}

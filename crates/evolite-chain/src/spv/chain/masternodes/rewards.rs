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

impl Chain {
    async fn reward_identity(
        &self,
        sdk: &dash_sdk::Sdk,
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
            Self::proved_reward_balance(sdk, path, owner),
        )
        .await
    }

    async fn proved_reward_balance(
        sdk: &dash_sdk::Sdk,
        path: &Path,
        owner: Identifier,
    ) -> Result<(Identity, u32), RewardWithdrawalError> {
        use RewardWithdrawalError as Error;
        let (identity, metadata) = Identity::fetch_with_metadata(sdk, owner, None)
            .await
            .map_err(|_| Error::Unavailable)?;
        let height: u64 = open_receipts(path)?
            .query_row(
                "SELECT MAX(
                    (SELECT COALESCE(MAX(proved_height),0) FROM reward_withdrawals WHERE owner=?1),
                    (SELECT COALESCE(MAX(proved_height),0) FROM reward_documents WHERE owner=?1))",
                [owner.as_slice()],
                |row| read_unsigned(row, 0),
            )
            .map_err(|_| Error::Persistence)?;
        if metadata.height < height {
            return Err(Error::Unavailable);
        }
        Ok((
            identity.ok_or(Error::Unavailable)?,
            metadata.core_chain_locked_height,
        ))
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

    async fn review_payout<'a>(
        &self,
        sdk: &dash_sdk::Sdk,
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
                || core_payout::current_anchor(self, &wallet, state.core_height),
                |id, anchor| {
                    core_payout::lookup(
                        sdk,
                        &self.reward_payout_cache,
                        wallet.network(),
                        id,
                        anchor,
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
    async fn review_for_read(
        &self,
        sdk: &dash_sdk::Sdk,
        path: &Path,
        wallet: Arc<PlatformWallet>,
        state: &mut RewardIdentity,
        retry_failed_scan: bool,
    ) -> Option<evolite_api::RewardReview> {
        match self
            .review_payout(sdk, wallet.clone(), state, retry_failed_scan)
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
            let manager = self.manager().await.ok()?;
            loop {
                let progress = manager.spv().sync_progress().await?;
                if progress
                    .chainlocks()
                    .ok()?
                    .live_chainlock()
                    .is_some_and(|(height, _)| height > state.core_height)
                {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(250)).await;
            }
            (state.identity, state.core_height) =
                Self::proved_reward_balance(sdk, path, owner).await.ok()?;
            self.review_payout(sdk, wallet, state, false)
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
        open_wallet_receipts(path, &wallet.wallet_id(), vault_id)?;
        let sdk = self.sdk().await.map_err(|_| Error::Unavailable)?;
        let mut state = self
            .reward_identity(&sdk, path, &wallet, owner, typed)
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
            self.recheck_recorded(path, owner).await?;
        }
        let listing =
            owner_history_if_authorized(has_wallet_key, restored::refresh(path, &sdk, owner)).await;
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
                Self::proved_reward_balance(&sdk, path, owner).await?;
        }
        let review = if has_wallet_key {
            self.review_for_read(&sdk, path, wallet, &mut state, retry_failed_scan)
                .await
        } else {
            None
        };
        let identity = state.identity;
        let version = sdk.version();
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
        let sdk = self.sdk().await.map_err(|_| Error::Unavailable)?;
        let expected = review.ok_or(Error::UnverifiedPayout)?;
        let state = self
            .reward_identity(&sdk, path, &wallet, owner, &Default::default())
            .await?;
        let (current, reviewed_key, key_path) = self
            .review_payout(&sdk, wallet.clone(), &state, false)
            .await?;
        if current != expected {
            return Err(Error::UnverifiedPayout);
        }
        let nonce = sdk
            .get_identity_nonce(owner, true, None)
            .await
            .map_err(|_| Error::Unavailable)?;
        let (identity, core_height) = Self::proved_reward_balance(&sdk, path, owner).await?;
        let payout_hash = current.payout_hash;
        let transfer_key = recheck_reward_key(&current, reviewed_key, &identity, core_height)?;
        check_amount(amount, identity.balance(), sdk.version())?;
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
        if core_payout::current_anchor(self, &wallet, current.core_height)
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
            sdk.version(),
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
        use dash_sdk::platform::transition::broadcast::BroadcastStateTransition;
        if !on(Feature::MasternodeWithdraw, crate::network::current()) {
            return Err(RewardWithdrawalError::NetworkDisabled);
        }
        let previous_request = RewardAttempt::last_request(&open_receipts(path)?, owner)?;
        if RewardAttempt::pending(&open_receipts(path)?, owner)?.is_some() {
            return Err(RewardWithdrawalError::AlreadyPending);
        }
        let wallet_id = wallet.wallet_id();
        let prepared = self
            .prepare_reward_withdrawal(path, wallet, keys, owner, amount, destination, review)
            .await?;
        let sdk = self
            .sdk()
            .await
            .map_err(|_| RewardWithdrawalError::Unavailable)?;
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
        let _response = prepared.transition.broadcast(&sdk, None).await;
        let id = identity_withdrawal_document_id(
            owner,
            prepared.attempt.nonce,
            &prepared.attempt.script,
        );
        let outcome = self
            .check_reward_receipt(path, &prepared.attempt)
            .await
            .unwrap_or(RewardWithdrawalOutcome::Unclear);
        Ok((id.into_buffer(), outcome))
    }

    /// Reconcile unfinished payouts without constructing or broadcasting another transition.
    async fn recheck_recorded(
        &self,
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
            self.check_reward_receipt(path, &attempt).await?;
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
        path: &Path,
        attempt: &RewardAttempt,
    ) -> Result<RewardWithdrawalOutcome, RewardWithdrawalError> {
        let status = self
            .identity_withdrawal_status(
                attempt.owner,
                attempt.nonce,
                attempt.amount,
                &attempt.script,
            )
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
}

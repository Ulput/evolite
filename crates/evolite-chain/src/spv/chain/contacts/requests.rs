//! The SDK owns the two request maps, the scan cursor and pending reservations.
//! A public reply on a private-capable network shares their recovery gates.

use super::*;
pub use evolite_api::ContactsChannel;
use evolite_api::{PrivateContactError as Refusal, PrivateContacts};
use platform_wallet::{PersistenceCapabilities, PlatformWalletError as WalletError};

#[cfg(test)]
mod tests;
mod write;
pub use write::{ContactApproval, ContactSeed, ContactSeedProvider};

const PRIVATE_PROTOCOL: u32 = 15;
pub const PRIVATE_CONTACT_SYNC_PAGES: usize = 8;

#[derive(Debug, PartialEq, Eq)]
pub enum ContactError {
    /// Public transitions only, for the existing credit-write outcome handler.
    Public(String),
    Private(Refusal),
}

impl From<Refusal> for ContactError {
    fn from(reason: Refusal) -> Self {
        Self::Private(reason)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContactWrite {
    Public,
    Private,
    /// The wallet found our previous request. No new transition was signed.
    Adopted,
    /// A private payment may have landed. Only a read may resolve it.
    Pending,
}

/// Never pass the SDK report's decrypted entries or identity IDs to diagnostics.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PrivateSync {
    pub complete: bool,
    pub next_position: u64,
    pub requests: usize,
    pub unpersisted: usize,
    pub read_to_end: usize,
}

impl From<platform_wallet::PrivateContactSyncReport> for PrivateSync {
    fn from(report: platform_wallet::PrivateContactSyncReport) -> Self {
        Self {
            complete: report.complete,
            next_position: report.next_position,
            requests: report.requests.len(),
            unpersisted: report.unpersisted_identities.len(),
            read_to_end: report.read_to_end.len(),
        }
    }
}

fn channel(protocol: u32) -> ContactsChannel {
    if protocol >= PRIVATE_PROTOCOL {
        ContactsChannel::Private
    } else {
        ContactsChannel::Public
    }
}

fn supports_private(caps: PersistenceCapabilities) -> bool {
    cfg!(feature = "pool")
        && caps.contains(PersistenceCapabilities::PRIVATE_CONTACT_SCAN_STATE_RESTART)
}

const UNKNOWN_DELIVERY: &str = "contact request outcome unknown";

/// Retain the public credit handler's categories without carrying peer ids,
/// document contents or arbitrary endpoint messages across the SDK boundary.
fn public_delivery_error(sdk: &dash_sdk::Error) -> ContactError {
    if sdk.is_state_transition_result_unconfirmed() {
        return ContactError::Public(UNKNOWN_DELIVERY.into());
    }
    public_contact_error(&sdk.to_string())
}

fn public_contact_error(text: &str) -> ContactError {
    if let Some((network, known)) = newer_protocol(text) {
        return ContactError::Public(format!(
            "a network at protocol version {network} newer than this SDK knows ({known})"
        ));
    }
    let message = text.to_ascii_lowercase();
    let category =
        if message.contains("duplicateuniqueindex") || message.contains("duplicate unique") {
            "duplicate unique index"
        } else if about_keys(text) {
            KEY_REFUSAL
        } else if message.contains("insufficient") || message.contains("is not enough") {
            "insufficient identity balance"
        } else if message.contains("state transition broadcast error") {
            "state transition broadcast error"
        } else {
            UNKNOWN_DELIVERY
        };
    ContactError::Public(category.into())
}

/// Only ordinary public failures belong to the credit-write outcome handler.
pub(super) fn resend_error(error: WalletError) -> ContactError {
    use WalletError::*;
    match error {
        Sdk(sdk) => public_delivery_error(&sdk),
        private @ (PrivateContactRecoveryUnsupported
        | PrivateContactPaymentsNotRestored
        | PrivateContactStoreNotRead(_)
        | PrivateContactRequestNeedsPrivateReply(_)
        | PrivateContactRequestPending(_)
        | SeedMismatch { .. }
        | SeedBindingUnanswered { .. }) => refusal(private).into(),
        // In particular, a malformed document can be reported after a public
        // broadcast. Keep its credit watch, without forwarding the document.
        InvalidIdentityData(_) | PublicContactRequestUnconfirmed(_) | Persistence(_) => {
            ContactError::Public(UNKNOWN_DELIVERY.into())
        }
        other => public_contact_error(&other.to_string()),
    }
}

fn refusal(error: WalletError) -> Refusal {
    use WalletError::*;
    match error {
        PrivateContactRecoveryUnsupported => Refusal::Unsupported,
        PrivateContactPaymentsNotRestored => Refusal::NotRestored,
        PrivateContactStoreNotRead(_) => Refusal::StoreNotRead,
        PrivateContactRequestNeedsPrivateReply(_) => Refusal::NeedsPrivateReply,
        PrivateContactRequestPending(_)
        | ShieldedSpendUnconfirmed { .. }
        | ShieldedBroadcastMaybeDelivered(_)
        | ShieldedBroadcastUnconfirmed { .. } => Refusal::Pending,
        PublicContactRequestUnconfirmed(_) => Refusal::PublicPending,
        SeedMismatch { .. } => Refusal::SeedMismatch,
        KeyDerivation(_) | ShieldedKeyDerivation(_) | IdentityIndexNotSet(_) | WalletLocked => {
            Refusal::KeysMissing
        }
        InvalidIdentityData(_) | SeedBindingUnanswered { .. } => Refusal::Scan,
        Persistence(_)
        | PersisterLoad(_)
        | PersisterStore(_)
        | PersisterFlush(_)
        | ShieldedStoreError(_) => Refusal::Persistence,
        ShieldedNoUnspentNotes | ShieldedInsufficientBalance { .. } => Refusal::NeedsFunds,
        ShieldedNotBound
        | ShieldedBalanceBusy
        | ShieldedNoRecordedAnchor(_)
        | ShieldedMerkleWitnessUnavailable(_) => Refusal::PoolNotReady,
        Sdk(_) | ContactSyncUnreachable { .. } => Refusal::Network,
        _ => Refusal::Failed,
    }
}

impl Chain {
    /// A local read. The SDK's initial network default is not proof of the protocol.
    pub async fn contacts_channel(&self) -> Result<ContactsChannel, String> {
        #[cfg(feature = "credit-demo")]
        if self.demo.is_some() {
            return Ok(ContactsChannel::Public);
        }
        let sdk = self.sdk().await?;
        Ok(match sdk.protocol_version_info().verified_version {
            Some(version) if version == sdk.protocol_version_number() => channel(version),
            _ => ContactsChannel::Unknown,
        })
    }

    pub async fn private_contacts_supported(&self) -> bool {
        matches!(self.contacts_channel().await, Ok(ContactsChannel::Private))
            && self
                .manager()
                .await
                .is_ok_and(|manager| supports_private(manager.persistence_capabilities()))
    }

    /// The SDK may release a discharged payment here. Call without a wallet state guard.
    pub async fn private_pair_held(
        &self,
        wallet: &PlatformWallet,
        sender: &Identifier,
        recipient: &Identifier,
    ) -> Result<bool, ContactError> {
        Ok(wallet
            .identity()
            .dashpay()
            .private_pair_held(sender, recipient)
            .await
            .map_err(refusal)?)
    }

    /// A hold for this peer is more specific than an unresolved transfer by
    /// the sender. The journal may know of it before the contact list does.
    pub async fn check_contact_pair(
        &self,
        wallet: &PlatformWallet,
        me: &Identifier,
        other: &Identifier,
        ready: &PrivateContacts,
        private: bool,
    ) -> Result<(), Refusal> {
        let local = ready.check(&other.to_string(Encoding::Base58), private);
        if matches!(local, Ok(()) | Err(Refusal::Unresolved))
            && wallet
                .identity()
                .dashpay()
                .private_pair_held(me, other)
                .await
                .map_err(refusal)?
        {
            return Err(Refusal::PairHeld);
        }
        local
    }

    /// Local snapshot only. The pool ledger may be busy behind a scan. Unknown funds
    /// must not be reported as a zero balance or become permission for a write.
    pub async fn private_contact_readiness(
        &self,
        wallet: &PlatformWallet,
        me: &Identifier,
    ) -> PrivateContacts {
        let mut state = PrivateContacts::default();
        match self.contacts_channel().await {
            Ok(ContactsChannel::Public) => state.channel = ContactsChannel::Public,
            Ok(ContactsChannel::Private) => {
                state.channel = ContactsChannel::Private;
                state.supported = self.private_contacts_supported().await;
                #[cfg(feature = "pool")]
                if state.supported
                    && let Err(reason) = self.contact_conditions(wallet, me, &mut state).await
                {
                    state.failure = Some(reason);
                }
                #[cfg(not(feature = "pool"))]
                let _ = (wallet, me);
            }
            _ => state.failure = Some(Refusal::Network),
        }
        state
    }

    #[cfg(feature = "pool")]
    async fn contact_conditions(
        &self,
        wallet: &PlatformWallet,
        me: &Identifier,
        state: &mut PrivateContacts,
    ) -> Result<(), Refusal> {
        use crate::pool::ACCOUNT;
        use dash_sdk::platform::dashpay::{
            PRIVATE_CONTACT_REQUEST_DOCUMENT_TYPE_NAME, private_contact_request_signing_keys,
        };
        use dash_sdk::platform::private_document_seal::private_document_sender_key;
        use platform_wallet::wallet::shielded::ShieldedLocalBalanceState;

        let ready = wallet
            .identity()
            .dashpay()
            .private_contact_readiness(me)
            .await
            .map_err(refusal)?;
        state.restored = ready.private_payments_restored;
        state.restore_failed = ready.private_payments_restore_failure.is_some();
        state.store_read = ready.private_store_read;
        state.unresolved = ready.unresolved_private_payment;

        let sdk = self.sdk().await.map_err(|_| Refusal::Network)?;
        let version = sdk.version();
        let contract = dpp::system_data_contracts::load_system_data_contract(
            dpp::data_contracts::SystemDataContract::Dashpay,
            version,
        )
        .map_err(|_| Refusal::Unsupported)?;
        {
            let view = wallet.state().await;
            let managed = view
                .identity_manager
                .managed_identity(me)
                .ok_or(Refusal::KeysMissing)?;
            let id = &managed.identity;
            state.keys_missing = managed.identity_index.is_none()
                || private_contact_request_signing_keys(&contract, id)
                    .map_err(|_| Refusal::Unsupported)?
                    .is_empty()
                || !id
                    .public_keys()
                    .keys()
                    .any(|key| private_document_sender_key(id, *key).is_ok());
        }
        // The SDK previews the minimum (one or two notes). It checks the actual
        // selection, including any extra Orchard actions, again before spending.
        let fee = platform_wallet::private_document_create_fee_for(
            &contract,
            PRIVATE_CONTACT_REQUEST_DOCUMENT_TYPE_NAME,
            1,
            version,
        )
        .map_err(|_| Refusal::Unsupported)?;
        state.fee_duffs = Some(fee.div_ceil(evolite_api::address_plan::CREDITS_PER_DUFF));
        let coordinator = self
            .coordinator()
            .await
            .map_err(|_| Refusal::PoolNotReady)?;
        if wallet.shielded_default_address(ACCOUNT).await.is_none()
            || !self.status().pool_passed.contains_key(&wallet.wallet_id())
        {
            return Ok(());
        }
        let balance = tokio::time::timeout(
            crate::pool::POOL_READ_WAIT,
            coordinator.local_balance_snapshot(wallet.wallet_id()),
        )
        .await
        .map_err(|_| Refusal::PoolNotReady)?
        .map_err(refusal)?;
        if let ShieldedLocalBalanceState::Ready(snapshot) = balance
            && let Some(account) = snapshot.accounts.get(&ACCOUNT)
            && account.is_established()
        {
            state.pool_ready = true;
            state.funded = account.spendable_credits >= fee;
        }
        Ok(())
    }

    /// A pass advances the SDK's per-identity cursors. Never set our own cursor
    /// from a partial report: some identities may have failed to persist.
    pub async fn sync_private_contacts(
        &self,
        wallet: &PlatformWallet,
        keys: &key_wallet::Wallet,
        max_pages: usize,
    ) -> Result<PrivateSync, ContactError> {
        match self.contacts_channel().await {
            Ok(ContactsChannel::Public) => {
                return Ok(PrivateSync {
                    complete: true,
                    ..Default::default()
                });
            }
            Ok(ContactsChannel::Private) => {}
            _ => return Err(Refusal::Network.into()),
        }
        if !self.private_contacts_supported().await {
            return Err(Refusal::Unsupported.into());
        }
        if keys.wallet_id != wallet.wallet_id() {
            return Err(Refusal::SeedMismatch.into());
        }
        #[cfg(feature = "pool")]
        if self.coordinator().await.is_err()
            || wallet
                .shielded_default_address(crate::pool::ACCOUNT)
                .await
                .is_none()
        {
            return Err(Refusal::PoolNotReady.into());
        }
        self.ready().map_err(|_| Refusal::Network)?;
        let crypto = dashpay::SeedCrypto(keys.clone());
        let report = wallet
            .identity()
            .dashpay()
            .sync_private_contact_requests(&crypto, max_pages.clamp(1, 16))
            .await
            .map_err(refusal)?;
        Ok(report.into())
    }

    pub(super) async fn sync_contact_accounts(
        &self,
        wallet: &PlatformWallet,
        keys: &key_wallet::Wallet,
    ) {
        if self.private_contacts_supported().await {
            // Best effort: never turn a completed payment into a retryable write.
            let _ = self
                .sync_private_contacts(wallet, keys, PRIVATE_CONTACT_SYNC_PAGES)
                .await;
        }
    }

    /// Restore the shielded journal before admitting either kind of reply.
    pub async fn restore_private_payments(
        &self,
        wallet: &PlatformWallet,
    ) -> Result<Vec<(Identifier, Identifier)>, ContactError> {
        #[cfg(feature = "pool")]
        {
            let coordinator = self
                .coordinator()
                .await
                .map_err(|_| Refusal::PoolNotReady)?;
            wallet
                .restore_private_contact_payments(&coordinator)
                .await
                .map_err(|_| Refusal::RestoreFailed.into())
        }
        #[cfg(not(feature = "pool"))]
        {
            let _ = wallet;
            Err(Refusal::Unsupported.into())
        }
    }

    /// Older spends have no journal entry. Opening them also protects public replies.
    pub async fn restore_pending_private_contact_requests(
        &self,
        wallet: &PlatformWallet,
        keys: &key_wallet::Wallet,
    ) -> Result<Vec<(Identifier, Identifier)>, ContactError> {
        #[cfg(feature = "pool")]
        {
            if keys.wallet_id != wallet.wallet_id() {
                return Err(Refusal::SeedMismatch.into());
            }
            let coordinator = self
                .coordinator()
                .await
                .map_err(|_| Refusal::PoolNotReady)?;
            let crypto = dashpay::SeedCrypto(keys.clone());
            wallet
                .restore_pending_private_contact_requests(&coordinator, &crypto)
                .await
                .map_err(|error| match refusal(error) {
                    Refusal::SeedMismatch => Refusal::SeedMismatch,
                    _ => Refusal::RestoreFailed,
                })
                .map_err(ContactError::from)
        }
        #[cfg(not(feature = "pool"))]
        {
            let _ = (wallet, keys);
            Err(Refusal::Unsupported.into())
        }
    }
}

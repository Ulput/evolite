//! Manual writes only. A network upgrade or a new incoming request between review
//! and send must never silently change which payment the user approved.

use super::*;
use dpp::identity::signer::Signer;
use platform_wallet::ContactRequest;
#[cfg(feature = "pool")]
use platform_wallet::wallet::shielded::CachedOrchardProver;

#[cfg(all(test, feature = "pool"))]
mod offline;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Route {
    PublicSend,
    PublicAccept,
    PrivateSend,
    ReplyInKind { private: bool },
}

impl Route {
    pub(super) fn private_payment(self) -> bool {
        matches!(
            self,
            Self::PrivateSend | Self::ReplyInKind { private: true }
        )
    }

    /// The caller passes spending authority only for the reviewed private payment.
    /// No signal (including a missing seed) can turn a private send into a public one.
    pub(super) fn select(
        expected: ContactsChannel,
        current: ContactsChannel,
        incoming_private: Option<bool>,
        has_seed: bool,
    ) -> Result<Self, Refusal> {
        if expected != current {
            return Err(Refusal::Network);
        }
        let route = match (current, incoming_private) {
            (ContactsChannel::Unknown, _) => return Err(Refusal::Network),
            (ContactsChannel::Public, None) => Self::PublicSend,
            (ContactsChannel::Public, Some(false)) => Self::PublicAccept,
            (ContactsChannel::Public, Some(true)) => return Err(Refusal::NeedsPrivateReply),
            (ContactsChannel::Private, None) => Self::PrivateSend,
            (ContactsChannel::Private, Some(private)) => Self::ReplyInKind { private },
        };
        if route.private_payment() != has_seed {
            return Err(if incoming_private.is_some() {
                Refusal::NeedsPrivateReply
            } else {
                Refusal::KeysMissing
            });
        }
        Ok(route)
    }

    /// Poll the signer, SDK call and payment only after admission. Keeping the
    /// continuation lazy also lets offline tests observe every refused write.
    pub(super) async fn run(
        self,
        proven_below: impl Future<Output = bool>,
        check_private: impl AsyncFnOnce(bool) -> Result<(), Refusal>,
        execute: impl Future<Output = Result<ContactWrite, ContactError>>,
    ) -> Result<ContactWrite, ContactError> {
        self.admit(proven_below, check_private).await?;
        execute.await
    }

    /// Only the selected gate is evaluated. The SDK repeats its own proved store
    /// read inside reply-in-kind, even for an incoming public document.
    pub(super) async fn admit(
        self,
        proven_below: impl Future<Output = bool>,
        check_private: impl AsyncFnOnce(bool) -> Result<(), Refusal>,
    ) -> Result<(), Refusal> {
        match self {
            Self::PublicSend | Self::PublicAccept => {
                if proven_below.await {
                    Ok(())
                } else {
                    Err(Refusal::Network)
                }
            }
            Self::PrivateSend | Self::ReplyInKind { .. } => {
                check_private(self.private_payment()).await
            }
        }
    }
}

/// A short-lived reference to the core's locked seed. The SDK drops this
/// owner immediately after deriving a reply's spend authority.
pub struct ContactSeed(pub Arc<dyn AsRef<[u8; 64]> + Send + Sync>);

impl AsRef<[u8]> for ContactSeed {
    fn as_ref(&self) -> &[u8] {
        self.0.as_ref().as_ref()
    }
}

/// No seed is acquired on an adopted or public reply.
pub type ContactSeedProvider<'a> = &'a (dyn Fn() -> Option<ContactSeed> + Sync);

/// A live session and the payment channel reviewed before any network work.
#[derive(Clone, Copy)]
pub struct ContactApproval<'a> {
    pub expected: ContactsChannel,
    pub locked: &'a tokio::sync::watch::Receiver<()>,
    pub seed: Option<ContactSeedProvider<'a>>,
}

struct Write<'a> {
    wallet: &'a PlatformWallet,
    keys: &'a key_wallet::Wallet,
    approval: ContactApproval<'a>,
    me: &'a Identifier,
    other: Identifier,
}

impl Chain {
    pub async fn add_contact(
        &self,
        wallet: &PlatformWallet,
        keys: &key_wallet::Wallet,
        approval: ContactApproval<'_>,
        me: &Identifier,
        other: Identifier,
    ) -> Result<ContactWrite, ContactError> {
        self.write_contact(
            Write {
                wallet,
                keys,
                approval,
                me,
                other,
            },
            None,
        )
        .await
    }

    pub async fn accept_contact(
        &self,
        wallet: &PlatformWallet,
        keys: &key_wallet::Wallet,
        approval: ContactApproval<'_>,
        me: &Identifier,
        other: Identifier,
    ) -> Result<ContactWrite, ContactError> {
        let request = {
            let state = wallet.state().await;
            let managed = state
                .identity_manager
                .managed_identity(me)
                .ok_or(Refusal::KeysMissing)?;
            // A background sync may already have established it while the dialog was open.
            if managed
                .dashpay()
                .established_contacts()
                .contains_key(&other)
            {
                return Ok(ContactWrite::Adopted);
            }
            managed
                .dashpay()
                .incoming_contact_requests()
                .get(&other)
                .cloned()
                .ok_or_else(|| {
                    ContactError::Public(tr!("There is no request from this identity").to_owned())
                })?
        };
        self.write_contact(
            Write {
                wallet,
                keys,
                approval,
                me,
                other,
            },
            Some(&request),
        )
        .await
    }

    async fn write_contact(
        &self,
        write: Write<'_>,
        request: Option<&ContactRequest>,
    ) -> Result<ContactWrite, ContactError> {
        let Write {
            wallet,
            keys,
            approval: ContactApproval { expected, seed, .. },
            me,
            other,
        } = write;
        if wallet.wallet_id() != keys.wallet_id {
            return Err(Refusal::SeedMismatch.into());
        }
        #[cfg(feature = "credit-demo")]
        if let Some(demo) = &self.demo {
            return if request.is_some() {
                demo.accept_contact(wallet, me, other).await
            } else {
                demo.add_contact(wallet, me, other).await
            }
            .map(|_| ContactWrite::Public)
            .map_err(ContactError::Public);
        }
        self.ready().map_err(|_| Refusal::Network)?;
        let current = self
            .contacts_channel()
            .await
            .map_err(|_| Refusal::Network)?;
        let route = Route::select(
            expected,
            current,
            request.map(ContactRequest::came_privately),
            seed.is_some(),
        )?;
        let sdk = self.sdk().await.map_err(|_| Refusal::Network)?;
        route
            .run(
                async { matches!(sdk.network_proven_below(PRIVATE_PROTOCOL).await, Ok(true)) },
                async |private| {
                    let ready = self.private_contact_readiness(wallet, me).await;
                    if ready.channel != ContactsChannel::Private {
                        return Err(Refusal::Network);
                    }
                    self.check_contact_pair(wallet, me, &other, &ready, private)
                        .await
                },
                self.execute_approved(&write, request, &sdk, route),
            )
            .await
    }

    async fn execute_approved(
        &self,
        write: &Write<'_>,
        request: Option<&ContactRequest>,
        sdk: &dash_sdk::Sdk,
        route: Route,
    ) -> Result<ContactWrite, ContactError> {
        let Write {
            wallet,
            keys,
            me,
            other,
            ..
        } = *write;
        let (_, signer) = Self::signing(wallet, keys, me)
            .await
            .map_err(|_| Refusal::KeysMissing)?;
        let signer = ContactSigner {
            signer,
            sdk,
            write,
            route,
            signed: AtomicBool::new(false),
            adopted: AtomicBool::new(false),
        };
        let crypto = dashpay::SeedCrypto(keys.clone());
        let result = Box::pin(self.execute_contact(&signer, &crypto, request)).await;
        // A transport error can follow the broadcast. The SDK keeps the pair
        // reserved whenever the payment might have reached the network, even
        // when the original error has no pending-specific variant.
        if result.is_err()
            && route.private_payment()
            && signer.signed.load(Ordering::Acquire)
            && !matches!(self.private_pair_held(wallet, me, &other).await, Ok(false))
        {
            return Ok(ContactWrite::Pending);
        }
        let outcome = signer.outcome(result.map_err(|error| *error))?;
        if write.approval.expected == ContactsChannel::Private && outcome != ContactWrite::Pending {
            Box::pin(self.sync_contact_accounts(wallet, keys)).await;
        }
        Ok(outcome)
    }

    async fn execute_contact(
        &self,
        signer: &ContactSigner<'_>,
        crypto: &dashpay::SeedCrypto,
        request: Option<&ContactRequest>,
    ) -> Result<(), Box<WalletError>> {
        let write = signer.write;
        let wallet = write.wallet;
        let view = wallet.identity().dashpay();
        match (signer.route, request) {
            (Route::PublicSend, None) => view
                .send_contact_request_with_external_signer(
                    write.me,
                    &write.other,
                    None,
                    AutoAcceptProofSource::None,
                    signer,
                    crypto,
                )
                .await
                .map(|_| ()),
            (Route::PublicAccept, Some(incoming)) => view
                .accept_contact_request_with_external_signer(incoming, signer, crypto)
                .await
                .map(|_| ()),
            #[cfg(feature = "pool")]
            (Route::PrivateSend, None) => {
                let coordinator = self
                    .coordinator()
                    .await
                    .map_err(|_| WalletError::ShieldedNotBound)?;
                let authority = write
                    .approval
                    .seed
                    .and_then(|get| get())
                    .ok_or(WalletError::WalletLocked)?;
                let seed = authority.as_ref();
                crate::pool::prove(wallet.send_private_contact_request(
                    &coordinator,
                    seed,
                    crate::pool::ACCOUNT,
                    write.me,
                    &write.other,
                    None,
                    AutoAcceptProofSource::None,
                    signer,
                    crypto,
                    &CachedOrchardProver::new(),
                ))
                .await
                .map(|_| ())
            }
            #[cfg(feature = "pool")]
            (Route::ReplyInKind { private }, Some(incoming)) => {
                let prover = CachedOrchardProver::new();
                let reply = wallet.accept_contact_request_replying_in_kind(
                    incoming,
                    signer,
                    crypto,
                    || async {
                        // Resolve funds lazily. A change to a private incoming during the SDK
                        // read must ask for new approval, never spend on public consent.
                        let provide = write.approval.seed.ok_or(
                            WalletError::PrivateContactRequestNeedsPrivateReply(write.other),
                        )?;
                        let coordinator = self
                            .coordinator()
                            .await
                            .map_err(|_| WalletError::ShieldedNotBound)?;
                        let seed = provide().ok_or(WalletError::WalletLocked)?;
                        Ok(platform_wallet::PrivateReplyPayment {
                            coordinator,
                            seed,
                            account: crate::pool::ACCOUNT,
                            prover: &prover,
                        })
                    },
                );
                if private {
                    crate::pool::prove(reply).await
                } else {
                    reply.await
                }
                .map(|_| ())
            }
            _ => Err(WalletError::PrivateContactRecoveryUnsupported),
        }
        .map_err(Box::new)
    }
}

/// A normal Add is not a request to rotate keys. The SDK reads the remote
/// store again *after* our initial standing check. At its signature boundary
/// it holds no manager lock and may have found an outgoing request on another device.
struct ContactSigner<'a> {
    signer: crate::key_signer::KeySigner,
    sdk: &'a dash_sdk::Sdk,
    write: &'a Write<'a>,
    route: Route,
    signed: AtomicBool,
    adopted: AtomicBool,
}

impl std::fmt::Debug for ContactSigner<'_> {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str("ContactSigner(hidden)")
    }
}

impl ContactSigner<'_> {
    async fn check(&self) -> Result<(), &'static str> {
        if !self.signed.load(Ordering::Acquire)
            && !matches!(self.write.approval.locked.has_changed(), Ok(false))
        {
            return Err("contact session closed");
        }
        if channel(self.sdk.protocol_version_number()) != self.write.approval.expected {
            return Err("contact protocol changed");
        }
        if self.route == Route::PrivateSend {
            let state = self.write.wallet.state().await;
            let me = state
                .identity_manager
                .managed_identity(self.write.me)
                .ok_or("contact sender changed")?;
            if me.dashpay().outgoing_request(&self.write.other).is_some() {
                self.adopted.store(true, Ordering::Release);
                return Err("request already recorded");
            }
        }
        Ok(())
    }

    fn outcome(&self, result: Result<(), WalletError>) -> Result<ContactWrite, ContactError> {
        let signed = self.signed.load(Ordering::Acquire);
        if self.adopted.load(Ordering::Acquire) {
            return Ok(ContactWrite::Adopted);
        }
        match result {
            Ok(()) if !signed => Ok(ContactWrite::Adopted),
            Ok(()) if self.route.private_payment() => Ok(ContactWrite::Private),
            Ok(()) => Ok(ContactWrite::Public),
            Err(error) => write_error(error, self.route, signed),
        }
    }
}

#[async_trait::async_trait]
impl Signer<IdentityPublicKey> for ContactSigner<'_> {
    fn can_sign_with(&self, key: &IdentityPublicKey) -> bool {
        self.signer.can_sign_with(key)
    }

    async fn sign(
        &self,
        key: &IdentityPublicKey,
        data: &[u8],
    ) -> Result<dpp::platform_value::BinaryData, dpp::ProtocolError> {
        self.check()
            .await
            .map_err(|reason| dpp::ProtocolError::Generic(reason.into()))?;
        let signature = self.signer.sign(key, data).await?;
        self.signed.store(true, Ordering::Release);
        Ok(signature)
    }

    async fn sign_create_witness(
        &self,
        key: &IdentityPublicKey,
        data: &[u8],
    ) -> Result<dpp::address_funds::AddressWitness, dpp::ProtocolError> {
        self.check()
            .await
            .map_err(|reason| dpp::ProtocolError::Generic(reason.into()))?;
        let witness = self.signer.sign_create_witness(key, data).await?;
        self.signed.store(true, Ordering::Release);
        Ok(witness)
    }
}

pub(super) fn write_error(
    error: WalletError,
    route: Route,
    signed: bool,
) -> Result<ContactWrite, ContactError> {
    // All SDK messages can carry identifiers. Preserve only the categories used
    // by the public credit handler, and never feed it a private uncertainty.
    // The public send can fail to decode or persist the confirmed document
    // after broadcast. Keep its credit watch until a proved sweep settles it.
    if signed
        && !route.private_payment()
        && matches!(
            error,
            WalletError::InvalidIdentityData(_) | WalletError::Persistence(_)
        )
    {
        return Err(ContactError::Public(UNKNOWN_DELIVERY.into()));
    }
    if matches!(error, WalletError::PrivateContactPaymentsNotRestored)
        && matches!(route, Route::PublicSend | Route::PublicAccept)
    {
        return Err(Refusal::Network.into());
    }
    if let WalletError::Sdk(ref sdk) = error {
        if sdk.is_state_transition_result_unconfirmed() {
            return if route.private_payment() {
                Ok(ContactWrite::Pending)
            } else {
                Err(ContactError::Public(UNKNOWN_DELIVERY.into()))
            };
        }
        if !route.private_payment() && signed {
            return Err(public_delivery_error(sdk));
        }
    }
    match refusal(error) {
        Refusal::Pending => Ok(ContactWrite::Pending),
        other => Err(other.into()),
    }
}

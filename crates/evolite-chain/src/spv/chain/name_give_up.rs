//! Giving up one of the wallet identity's DPNS names (DPNS v3, Platform protocol 15)
//! — free it (its `domain` deleted: anybody may take it) or close it for good (a `tombstone`:
//! nobody can). platform-wallet reads the name again before signing, checks it is still the
//! document shown, and forgets it only once the network confirmed it gone.

use dpp::identity::accessors::IdentityGettersV0;
use dpp::identity::identity_public_key::accessors::v0::IdentityPublicKeyGettersV0;
use dpp::identity::signer::Signer;
use dpp::identity::{IdentityPublicKey, KeyType, Purpose, SecurityLevel};
use dpp::platform_value::Identifier;
use dpp::platform_value::string_encoding::Encoding;
use platform_wallet::PlatformWallet;
use platform_wallet::PlatformWalletError;
use platform_wallet::wallet::identity::network::DpnsNameGiveUpMethod;

use super::{Chain, name_credits_gate};

/// What the network accepts for giving up one name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GiveUpChoices {
    /// The name's `domain` document (base58): the give-up is for this one only.
    pub document_id: String,
    /// Free it (delete). `false` for a contested name (3–19 of `a-z01-`): it can only be closed.
    pub can_free: bool,
    /// Close it for good (tombstone).
    pub can_close: bool,
}

/// Which name to give up: its label, the `domain` document shown to the person, and whether
/// to close it for good instead of freeing it.
#[derive(Clone, Copy, Debug)]
pub struct GiveUpTarget<'a> {
    pub label: &'a str,
    pub document_id: &'a str,
    pub close: bool,
}

/// Why a give-up (or its choices) did not go as asked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GiveUpError {
    /// The network is not proved at the protocol it needs (`needs`): nothing was sent.
    NotAtProtocol { needs: u32 },
    /// The identity has no such name (any more).
    NoSuchName,
    /// It was sent and its outcome is not known: it may still land (or an earlier one may).
    Unconfirmed(String),
    /// Anything else, in the error's words.
    Failed(String),
}

/// What a read of the network says of one name of an identity, now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NameNow {
    /// Registered, and the identity's.
    There,
    /// Not registered (any more).
    Gone,
    /// The domain is absent and the network proved the permanent tombstone.
    Tombstoned,
    /// The read failed or says neither: nothing is known.
    Unknown,
}

/// Absence alone never proves a permanent closure. A different document
/// might be a later registration, so it cannot disprove the recorded attempt.
pub fn name_now_of(
    read: &Result<GiveUpChoices, GiveUpError>,
    document: Option<&str>,
    close: bool,
    tombstone: Option<bool>,
) -> NameNow {
    match read {
        Ok(current) if document.is_none_or(|id| id == current.document_id) => NameNow::There,
        Err(GiveUpError::NoSuchName) if !close => NameNow::Gone,
        Err(GiveUpError::NoSuchName) if tombstone == Some(true) => NameNow::Tombstoned,
        _ => NameNow::Unknown,
    }
}

/// The class of a platform-wallet error of a give-up.
pub fn give_up_failure(error: &PlatformWalletError) -> GiveUpError {
    match error {
        PlatformWalletError::Sdk(dash_sdk::Error::ProtocolVersionNotActive {
            required, ..
        }) => GiveUpError::NotAtProtocol { needs: *required },
        PlatformWalletError::DpnsNameNotFound { .. } => GiveUpError::NoSuchName,
        PlatformWalletError::Sdk(dash_sdk::Error::StateTransitionResultUnconfirmed(_)) => {
            GiveUpError::Unconfirmed(error.to_string())
        }
        other => GiveUpError::Failed(other.to_string()),
    }
}

impl Chain {
    /// The DPNS names of the wallet's identity `me`, in the wallet's order (the
    /// first is its main one).
    pub async fn names_of(&self, wallet: &PlatformWallet, me: &Identifier) -> Vec<String> {
        let state = wallet.state().await;
        super::identities::of_wallet(&state.identity_manager, wallet.wallet_id())
            .find(|m| m.identity.id() == *me)
            .map(|m| m.dpns_names.iter().map(|n| n.label.clone()).collect())
            // default-ok: an identity not in the wallet has no names of its own
            .unwrap_or_default()
    }

    /// Reconcile both the poll and the dialog against the same proof rules.
    pub async fn name_now(
        &self,
        label: &str,
        document: Option<&str>,
        close: bool,
        read: &Result<GiveUpChoices, GiveUpError>,
    ) -> NameNow {
        let tombstone = if close && matches!(read, Err(GiveUpError::NoSuchName)) {
            match self.sdk().await {
                Ok(sdk) => sdk.is_dpns_name_tombstoned(label).await.ok(),
                Err(_) => None,
            }
        } else {
            None
        };
        name_now_of(read, document, close, tombstone)
    }

    /// Takes `label` out of the wallet's list of `me`'s names: the network no longer has it.
    pub async fn forget_name(&self, wallet: &PlatformWallet, me: &Identifier, label: &str) {
        let mut state = wallet.state_mut().await;
        let Some(managed) = state.identity_manager.managed_identity_mut(me) else {
            return;
        };
        let same: Vec<String> = managed
            .dpns_names
            .iter()
            .filter(|n| n.label.eq_ignore_ascii_case(label))
            .map(|n| n.label.clone())
            .collect();
        for name in same {
            managed.remove_dpns_name(&name, wallet.persister());
        }
    }

    /// What the network accepts for `me` to give up `label`; nothing is signed.
    pub async fn give_up_choices(
        &self,
        wallet: &PlatformWallet,
        me: &Identifier,
        label: &str,
    ) -> Result<GiveUpChoices, GiveUpError> {
        self.ready().map_err(GiveUpError::Failed)?;
        let choices = wallet
            .identity()
            .dpns_name_give_up_choices(me, label)
            .await
            .map_err(|e| give_up_failure(&e))?;
        Ok(GiveUpChoices {
            document_id: choices.document_id.to_string(Encoding::Base58),
            can_free: choices.can_delete,
            can_close: choices.can_tombstone,
        })
    }

    /// Gives up `target.label` of `me` — closes it for good (`target.close`) or frees it — if it
    /// is still the `target.document_id` shown. Signed by the identity's HIGH key from this
    /// phrase, and only it. `needed`: the credits it may take, judged first
    /// ([`name_credits_gate`]): short or unknown, nothing is sent. The names are read again after.
    pub async fn give_up_name(
        &self,
        wallet: &PlatformWallet,
        keys: &key_wallet::Wallet,
        me: &Identifier,
        target: GiveUpTarget<'_>,
        needed: evolite_api::Duffs,
    ) -> Result<(), GiveUpError> {
        self.ready().map_err(GiveUpError::Failed)?;
        let expected = Identifier::from_string(target.document_id, Encoding::Base58)
            .map_err(|e| GiveUpError::Failed(e.to_string()))?;
        let (identity, signer) = Self::signing(wallet, keys, me)
            .await
            .map_err(GiveUpError::Failed)?;
        let key = identity
            .public_keys()
            .values()
            .find(|k| {
                k.purpose() == Purpose::AUTHENTICATION
                    && k.security_level() == SecurityLevel::HIGH
                    && k.key_type() == KeyType::ECDSA_SECP256K1
                    && k.disabled_at().is_none()
                    && Signer::<IdentityPublicKey>::can_sign_with(&signer, k)
            })
            .ok_or_else(|| {
                GiveUpError::Failed(
                    tr!("The identity has no HIGH key from your phrase: there is nothing to sign with")
                        .into(),
                )
            })?
            .id();
        let only = crate::key_signer::OneKey::new(&signer, key);
        let method = if target.close {
            DpnsNameGiveUpMethod::Tombstone
        } else {
            DpnsNameGiveUpMethod::Delete
        };
        // The credits judged first: short or unknown, nothing is sent.
        let credits = wallet.identity().refresh_identity_balance(me).await.ok();
        name_credits_gate(credits, needed).map_err(GiveUpError::Failed)?;
        wallet
            .identity()
            .give_up_dpns_name(me, target.label, &expected, method, &only)
            .await
            .map_err(|e| give_up_failure(&e))?;
        // The names in the store again, so the interface shows it gone at once.
        let _ = wallet.identity().sync_dpns_names(me).await;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The SDK's refusal below protocol 15 is «not at the
    /// protocol», an unconfirmed result is «unconfirmed», a name not there is «no such name».
    /// Mutant: the protocol refusal read as any failure → red.
    #[test]
    fn a_give_ups_errors_read_by_their_class() {
        let below = PlatformWalletError::Sdk(dash_sdk::Error::ProtocolVersionNotActive {
            method: "get_documents",
            required: 15,
            feature: None,
            network: 14,
            pinned: false,
            cause: None,
        });
        assert_eq!(
            give_up_failure(&below),
            GiveUpError::NotAtProtocol { needs: 15 }
        );
        let unconfirmed =
            PlatformWalletError::Sdk(dash_sdk::Error::StateTransitionResultUnconfirmed(Box::new(
                dash_sdk::Error::Generic("timed out".into()),
            )));
        assert!(matches!(
            give_up_failure(&unconfirmed),
            GiveUpError::Unconfirmed(_)
        ));
        let gone = PlatformWalletError::DpnsNameNotFound {
            name: "alice".into(),
        };
        assert_eq!(give_up_failure(&gone), GiveUpError::NoSuchName);
        let other = PlatformWalletError::InvalidParameter("x".into());
        assert!(matches!(give_up_failure(&other), GiveUpError::Failed(_)));
    }

    /// A name is «gone» only when the network says it is not registered; a read that failed
    /// says nothing of it. Mutant: a failed read taken as «gone» → red.
    #[test]
    fn only_a_name_not_registered_is_gone() {
        let there = GiveUpChoices {
            document_id: "d".into(),
            can_free: true,
            can_close: true,
        };
        assert_eq!(
            name_now_of(&Ok(there.clone()), Some("d"), false, None),
            NameNow::There
        );
        assert_eq!(
            name_now_of(&Err(GiveUpError::NoSuchName), None, false, None),
            NameNow::Gone
        );
        let missing = Err(GiveUpError::NoSuchName);
        for proof in [None, Some(false)] {
            assert_eq!(
                name_now_of(&missing, Some("d"), true, proof),
                NameNow::Unknown
            );
        }
        assert_eq!(
            name_now_of(&missing, Some("d"), true, Some(true)),
            NameNow::Tombstoned
        );
        assert_eq!(
            name_now_of(&Ok(there), Some("old"), false, None),
            NameNow::Unknown
        );
        for failed in [
            GiveUpError::Failed("no answer".into()),
            GiveUpError::Unconfirmed("x".into()),
            GiveUpError::NotAtProtocol { needs: 15 },
        ] {
            assert_eq!(
                name_now_of(&Err(failed), None, false, None),
                NameNow::Unknown
            );
        }
    }
}

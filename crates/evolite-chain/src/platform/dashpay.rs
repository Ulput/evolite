//! DashPay on platform-wallet: the contact crypto from the open wallet's keys, and what the
//! interface shows of contacts and profiles.
//!
//! platform-wallet keeps no private keys, so DIP-15's key work (ECDH for the encrypted xpub,
//! account references, contactInfo) is done here, from the keys derived from the phrase while
//! the wallet is open, through its [`ContactCryptoProvider`].

use std::collections::HashMap;

use async_trait::async_trait;
#[cfg(feature = "pool")]
use dash_sdk::platform::{
    dashpay::{PrivateContactRequest, PrivateContactRequestSender, seal_private_contact_request},
    private_document_entries::PrivateDocumentEntries,
    private_document_scan::PrivateDocumentScan,
};
use dpp::platform_value::string_encoding::Encoding;
use dpp::prelude::Identifier;
use dpp::secp256k1::SecretKey;
#[cfg(feature = "pool")]
use dpp::{
    identity::{Identity, KeyID},
    platform_value::BinaryData,
    prelude::DataContract,
    version::PlatformVersion,
};
use evolite_api::{Activity, ActivityKind, Contact, ContactState, Profile, Timestamp};
use key_wallet::bip32::{ChildNumber, DerivationPath, ExtendedPubKey};
#[cfg(feature = "pool")]
use platform_wallet::PrivateDocumentKeyPaths;
use platform_wallet::{
    ContactCryptoProvider, ContactInfoOpened, ContactInfoSealed, DashPayProfile, ManagedIdentity,
    PlatformWalletError,
};
use zeroize::Zeroizing;

#[cfg(all(test, feature = "pool"))]
pub(crate) mod private_tests;

/// Wipe the derived scalar in place even if the SDK refuses the request.
struct ContactSecret<'a>(&'a mut SecretKey);

impl Drop for ContactSecret<'_> {
    fn drop(&mut self) {
        self.0.non_secure_erase();
    }
}

/// DashPay crypto from the open wallet's keys.
pub struct SeedCrypto(pub key_wallet::Wallet);

#[allow(
    clippy::result_large_err,
    reason = "PlatformWalletError is the error type ContactCryptoProvider requires; these helpers feed it"
)]
impl SeedCrypto {
    fn xprv(&self, path: &DerivationPath) -> Result<Zeroizing<[u8; 32]>, PlatformWalletError> {
        let x = self.0.derive_extended_private_key(path).map_err(|_| {
            PlatformWalletError::InvalidIdentityData("contact key derivation failed".into())
        })?;
        Ok(x.private_key.to_bytes())
    }

    fn secret(&self, path: &DerivationPath) -> Result<SecretKey, PlatformWalletError> {
        SecretKey::from_secret_bytes(*self.xprv(path)?)
            .map_err(|_| PlatformWalletError::KeyDerivation("invalid contact key".into()))
    }

    fn contact_info_child(
        &self,
        root: &DerivationPath,
        index: u32,
        enc: bool,
    ) -> Result<Zeroizing<[u8; 32]>, PlatformWalletError> {
        let feature = if enc {
            key_wallet::dip9::DASHPAY_CONTACT_INFO_ENC_TO_USER_ID_CHILD
        } else {
            key_wallet::dip9::DASHPAY_CONTACT_INFO_PRIVATE_DATA_CHILD
        };
        let child = |i| {
            ChildNumber::from_hardened_idx(i)
                .map_err(|e| PlatformWalletError::InvalidIdentityData(e.to_string()))
        };
        let path = root.clone().extend([child(feature)?, child(index)?]);
        self.xprv(&path)
    }
}

#[async_trait]
#[allow(
    clippy::result_large_err,
    reason = "PlatformWalletError is the error type ContactCryptoProvider requires"
)]
impl ContactCryptoProvider for SeedCrypto {
    async fn receiving_xpub(
        &self,
        path: &DerivationPath,
    ) -> Result<ExtendedPubKey, PlatformWalletError> {
        self.0
            .derive_extended_public_key(path)
            .map_err(|e| PlatformWalletError::InvalidIdentityData(e.to_string()))
    }

    async fn ecdh_shared_secret(
        &self,
        path: &DerivationPath,
        peer: &dpp::secp256k1::PublicKey,
    ) -> Result<Zeroizing<[u8; 32]>, PlatformWalletError> {
        let mut secret = self.secret(path)?;
        let key = ContactSecret(&mut secret);
        Ok(Zeroizing::new(platform_encryption::derive_shared_key_ecdh(
            key.0, peer,
        )))
    }

    #[cfg(feature = "pool")]
    async fn scan_private_document_page(
        &self,
        keys: &PrivateDocumentKeyPaths,
        data_contract_id: Identifier,
        document_type_name: &str,
        start_position: u64,
        page: &PrivateDocumentEntries,
    ) -> Result<PrivateDocumentScan, PlatformWalletError> {
        self.scan_private_document_pages(
            keys,
            data_contract_id,
            document_type_name,
            &[(start_position, page)],
        )
        .await?
        .pop()
        .ok_or_else(|| PlatformWalletError::InvalidIdentityData("missing contact scan".into()))
    }

    #[cfg(feature = "pool")]
    async fn scan_private_document_pages(
        &self,
        keys: &PrivateDocumentKeyPaths,
        data_contract_id: Identifier,
        document_type_name: &str,
        pages: &[(u64, &PrivateDocumentEntries)],
    ) -> Result<Vec<PrivateDocumentScan>, PlatformWalletError> {
        // The SDK wipes each scalar, including a partially derived batch on error.
        let keys = keys.scan_keys(|path| self.secret(path))?;
        let target = platform_encryption::PrivateDocumentTarget {
            contract_id: data_contract_id.to_buffer(),
            document_type_name,
        };
        Ok(pages
            .iter()
            .map(|(start, page)| keys.scan_page(&target, *start, page))
            .collect())
    }

    #[cfg(feature = "pool")]
    async fn seal_private_contact_request(
        &self,
        sender_encryption_key_path: &DerivationPath,
        dashpay_contract: &DataContract,
        sender: &Identity,
        sender_encryption_key_id: KeyID,
        signing_key_id: KeyID,
        signature: &[u8; 65],
        recipient: &Identity,
        recipient_key_id: KeyID,
        request: &PrivateContactRequest,
        esk_seed: &[u8; 32],
        platform_version: &PlatformVersion,
    ) -> Result<BinaryData, PlatformWalletError> {
        let mut secret = self.secret(sender_encryption_key_path)?;
        let key = ContactSecret(&mut secret);
        seal_private_contact_request(
            dashpay_contract,
            &PrivateContactRequestSender {
                identity: sender,
                encryption_key_id: sender_encryption_key_id,
                encryption_secret_key: key.0,
                signing_key_id,
                signature,
            },
            recipient,
            recipient_key_id,
            request,
            esk_seed,
            platform_version,
        )
        // The SDK's validation errors can name an identity.
        .map_err(|_| PlatformWalletError::InvalidIdentityData("contact sealing failed".into()))
    }

    async fn export_auto_accept_private_key(
        &self,
        path: &DerivationPath,
    ) -> Result<dpp::secp256k1::SecretKey, PlatformWalletError> {
        self.secret(path)
    }

    async fn export_invitation_private_key(
        &self,
        path: &DerivationPath,
    ) -> Result<dpp::secp256k1::SecretKey, PlatformWalletError> {
        self.secret(path)
    }

    async fn account_reference(
        &self,
        path: &DerivationPath,
        compact_xpub: &[u8],
        account_index: u32,
        version: u32,
    ) -> Result<u32, PlatformWalletError> {
        Ok(platform_encryption::calculate_account_reference(
            &*self.xprv(path)?,
            compact_xpub,
            account_index,
            version,
        ))
    }

    async fn unmask_account_reference(
        &self,
        path: &DerivationPath,
        compact_xpub: &[u8],
        account_reference: u32,
    ) -> Result<(u32, u32), PlatformWalletError> {
        Ok(platform_encryption::unmask_account_reference(
            account_reference,
            &*self.xprv(path)?,
            compact_xpub,
        ))
    }

    async fn contact_info_seal(
        &self,
        root_path: &DerivationPath,
        derivation_index: u32,
        contact_id: &[u8; 32],
        plaintext: &[u8],
        iv: &[u8; 16],
    ) -> Result<ContactInfoSealed, PlatformWalletError> {
        let enc = self.contact_info_child(root_path, derivation_index, true)?;
        let private = self.contact_info_child(root_path, derivation_index, false)?;
        Ok(ContactInfoSealed {
            enc_to_user_id: platform_encryption::encrypt_enc_to_user_id(&enc, contact_id),
            private_data: platform_encryption::encrypt_private_data(&private, iv, plaintext),
        })
    }

    async fn contact_info_open(
        &self,
        root_path: &DerivationPath,
        derivation_index: u32,
        enc_to_user_id: &[u8; 32],
        blob: &[u8],
    ) -> Result<ContactInfoOpened, PlatformWalletError> {
        let enc = self.contact_info_child(root_path, derivation_index, true)?;
        let private = self.contact_info_child(root_path, derivation_index, false)?;
        Ok(ContactInfoOpened {
            contact_id: platform_encryption::decrypt_enc_to_user_id(&enc, enc_to_user_id),
            private_data: platform_encryption::decrypt_private_data(&private, blob)
                .map_err(|e| PlatformWalletError::InvalidIdentityData(e.to_string()))?,
        })
    }
}

pub fn base58(id: &Identifier) -> String {
    id.to_string(Encoding::Base58)
}

/// The wallet's history (txid and operation) with the DashPay contact named on payments to and
/// from contacts: "@alice", or a short id for one without a name.
pub fn name_payments(
    managed: &ManagedIdentity,
    names: &HashMap<String, Option<String>>,
    records: Vec<(String, Activity)>,
) -> Vec<(String, Activity)> {
    let payees: HashMap<&str, String> = managed
        .dashpay()
        .payments
        .iter()
        .map(|(txid, entry)| {
            let id = base58(&entry.counterparty_id);
            let shown = Contact {
                name: names.get(&id).cloned().flatten(),
                identity_id: id,
                profile: Profile::default(),
                state: ContactState::Established,
                payments: 0,
                last_payment: None,
                channel_broken: false,
                channel_preparing: false,
                sent_privately: false,
                received_privately: false,
                record: Default::default(),
            }
            .handle();
            (txid.as_str(), shown)
        })
        .collect();
    name_history(&payees, records)
}

/// Names the counterparty of the operations whose txid `payees` knows, unless the operation
/// already says who.
fn name_history(
    payees: &HashMap<&str, String>,
    mut records: Vec<(String, Activity)>,
) -> Vec<(String, Activity)> {
    for (txid, act) in &mut records {
        let Some(payee) = payees.get(txid.as_str()) else {
            continue;
        };
        match &mut act.kind {
            ActivityKind::Received { from: from @ None } => *from = Some(payee.clone()),
            // A payment to several is named recipient by recipient, by address
            // (`convert::name_contact_payments`): its first one need not be this contact.
            ActivityKind::Sent { to }
                if act.detail.as_deref().is_none_or(|d| d.sent_to.len() < 2) =>
            {
                *to = payee.clone()
            }
            _ => {}
        }
    }
    records
}

/// Text someone else wrote (a profile, an NFT), as it may be shown: without control characters
/// (but line breaks), the marks and overrides that change text direction, and invisible
/// characters. With them a name could show as something else — `@alice` written backwards
/// behind an override — once the interface reorders text with Arabic in it.
pub fn shown(text: &str) -> String {
    text.chars()
        .filter(|&c| {
            c == '\n'
                || !(c.is_control()
                    || matches!(
                        c,
                        '\u{061c}'
                            | '\u{200b}'..='\u{200f}'
                            | '\u{202a}'..='\u{202e}'
                            | '\u{2060}'..='\u{2069}'
                            | '\u{feff}'
                    ))
        })
        .collect()
}

/// What the interface shows of a DashPay profile. `avatar`: the key of its picture, when the
/// core has the bytes and they match the profile's hash.
pub fn profile_of(p: &DashPayProfile, avatar: Option<String>) -> Profile {
    let text = |s: &Option<String>| s.as_deref().map(shown).filter(|s| !s.trim().is_empty());
    Profile {
        display: text(&p.display_name),
        // DashPay's "publicMessage" is what the profile says about the person; `bio` is an
        // older field some clients write.
        about: text(&p.public_message).or_else(|| text(&p.bio)),
        avatar,
        avatar_url: text(&p.avatar_url),
        updated_at: None,
    }
}

/// Whether a contact's picture is downloaded. Not for a request someone sent us: until it is
/// accepted the sender is a stranger, and fetching their picture would tell their server this
/// computer's address and when the wallet is online — for the price of one request.
pub fn fetches_picture(state: ContactState) -> bool {
    state != ContactState::Incoming
}

/// The identity's contacts: requests both ways and the contacts made, newest first; requests
/// from hidden senders left out. `names`: DPNS labels known for identities; `avatar`: the
/// picture key for an identity, when the core has it; `paid_at`: when the wallet's history has
/// the transaction with this txid (DashPay keeps payments by txid, without a time).
/// An established contact's two dates — our request to them, theirs to us —
/// as each side wrote it in Platform (milliseconds).
pub fn contact_dates(contact: &platform_wallet::EstablishedContact) -> (Option<u64>, Option<u64>) {
    (
        Some(contact.outgoing_request.created_at),
        Some(contact.incoming_request.created_at),
    )
}

pub fn contacts_of(
    managed: &ManagedIdentity,
    names: &HashMap<String, Option<String>>,
    avatar: impl Fn(&Identifier, &DashPayProfile) -> Option<String>,
    paid_at: impl Fn(&str) -> Option<Timestamp>,
    has_account: impl Fn(&Identifier) -> bool,
) -> Vec<Contact> {
    let dashpay = managed.dashpay();
    let ms = |ms: u64| (ms / 1000) as i64;
    let profile = |id: &Identifier, state: ContactState| {
        dashpay
            .contact_profiles
            .get(id)
            .and_then(|entry| entry.profile.as_ref())
            .map(|p| {
                let picture = fetches_picture(state).then(|| avatar(id, p)).flatten();
                profile_of(p, picture)
            })
            .unwrap_or_default() // default-ok: a contact without a profile: an empty one
    };
    // Both ways: how many, and the latest the history has a time for.
    let payments = |id: &Identifier| {
        let mut count = 0;
        let mut last = None;
        for (txid, entry) in &dashpay.payments {
            if entry.counterparty_id == *id {
                count += 1;
                last = last.max(paid_at(txid));
            }
        }
        (count, last)
    };
    let mut out = Vec::new();
    let mut add =
        |id: &Identifier, state, channel_broken: bool, (you, they): (Option<u64>, Option<u64>)| {
            let key = base58(id);
            let privacy = dashpay.private_contact(id);
            let (payments, last_payment) = if state == ContactState::Established {
                payments(id)
            } else {
                (0, None)
            };
            out.push(Contact {
                name: names.get(&key).cloned().flatten(),
                identity_id: key,
                profile: profile(id, state),
                state,
                payments,
                last_payment,
                channel_broken,
                // Only an established channel can be awaiting the wallet's
                // account drain. A permanent refusal needs a new request.
                channel_preparing: state == ContactState::Established
                    && !channel_broken
                    && !has_account(id),
                sent_privately: privacy.as_ref().is_some_and(|p| p.sent_privately),
                received_privately: privacy.as_ref().is_some_and(|p| p.received_privately),
                record: evolite_api::ContactRecord {
                    you_added: you.map(ms),
                    they_added: they.map(ms),
                    ..Default::default()
                },
            });
        };
    for (id, contact) in dashpay.established_contacts() {
        if contact.is_hidden {
            continue;
        }
        add(
            id,
            ContactState::Established,
            contact.payment_channel_broken,
            contact_dates(contact),
        );
    }
    for (id, request) in dashpay.sent_contact_requests() {
        if !dashpay.established_contacts().contains_key(id)
            && (!dashpay.incoming_contact_requests().contains_key(id)
                || managed.is_sender_ignored(id))
        {
            add(
                id,
                ContactState::Outgoing,
                false,
                (Some(request.created_at), None),
            );
        }
    }
    for (id, request) in dashpay.incoming_contact_requests() {
        if !dashpay.established_contacts().contains_key(id) && !managed.is_sender_ignored(id) {
            add(
                id,
                ContactState::Incoming,
                false,
                (
                    dashpay
                        .sent_contact_requests()
                        .get(id)
                        .map(|sent| sent.created_at),
                    Some(request.created_at),
                ),
            );
        }
    }
    // UC-5.2: by the date both had a request (the later one), the newest first.
    // A contact with no date known goes last (`None` is the smallest), not by another date.
    out.sort_by_key(|c| std::cmp::Reverse(c.record.mutual()));
    out
}

/// Where `to` stands among `managed`'s contacts in platform-wallet's state at this moment —
/// what a new contact request is checked against, not a snapshot of whichever
/// identity was shown when it was made. Hiding is not looked at: a hidden contact made is
/// still among the established ones, and a hidden request to us is `Incoming` — ours may go.
pub fn standing(managed: &ManagedIdentity, to: &Identifier) -> Option<ContactState> {
    let dashpay = managed.dashpay();
    standing_of(
        dashpay.established_contacts().contains_key(to),
        dashpay.sent_contact_requests().contains_key(to),
        dashpay.incoming_contact_requests().contains_key(to),
    )
}

/// The contact made, else our request sent, else theirs; `None`: no request either way.
fn standing_of(established: bool, sent: bool, incoming: bool) -> Option<ContactState> {
    if established {
        Some(ContactState::Established)
    } else if sent {
        Some(ContactState::Outgoing)
    } else if incoming {
        Some(ContactState::Incoming)
    } else {
        None
    }
}

/// A `profile` document of the DashPay contract, as platform-wallet reads one.
pub fn profile_from_document(doc: &dpp::document::Document) -> DashPayProfile {
    use dpp::document::DocumentV0Getters;
    use dpp::platform_value::Value;
    let props = doc.properties();
    let text = |key: &str| {
        props
            .get(key)
            .and_then(|v: &Value| v.as_str().map(ToString::to_string))
            .filter(|s| !s.is_empty())
    };
    let bytes = |key: &str| props.get(key).and_then(|v: &Value| v.as_bytes_slice().ok());
    let public_message = text("publicMessage");
    DashPayProfile {
        display_name: text("displayName"),
        bio: public_message.clone(),
        avatar_url: text("avatarUrl"),
        avatar_hash: bytes("avatarHash").and_then(|b| <[u8; 32]>::try_from(b).ok()),
        avatar_fingerprint: bytes("avatarFingerprint").and_then(|b| <[u8; 8]>::try_from(b).ok()),
        public_message,
        // platform-wallet 5.1: the payment addresses a profile may publish, as the document has
        // them (evolite reads none of them yet).
        core_payment_address: bytes("corePaymentAddress").map(<[u8]>::to_vec),
        platform_payment_address: bytes("platformPaymentAddress").map(<[u8]>::to_vec),
        shielded_address: bytes("shieldedAddress").map(<[u8]>::to_vec),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_contacts_preserve_legacy_dates_and_merge_replayed_requests_by_peer() {
        use dpp::identity::{Identity, v0::IdentityV0};
        use platform_wallet::{ContactRequest, EstablishedContact};

        let [me, legacy, mixed, waiting, ignored, sent] =
            [1, 2, 3, 4, 5, 6].map(|n| Identifier::from([n; 32]));
        let mut owner = ManagedIdentity::new(
            Identity::V0(IdentityV0 {
                id: me,
                public_keys: Default::default(),
                balance: 0,
                revision: 1,
            }),
            0,
        );
        let request =
            |from, to, height, ms| ContactRequest::new(from, to, 0, 0, 0, Vec::new(), height, ms);
        for (peer, height) in [(legacy, 1), (mixed, 0)] {
            owner.apply_established_contact(EstablishedContact::new(
                peer,
                request(me, peer, 1, 1000),
                request(peer, me, height, 2000),
            ));
        }
        owner.apply_sent_contact_request(request(me, waiting, 0, 3000));
        owner.apply_sent_contact_request(request(me, sent, 0, 4000));
        for _ in 0..2 {
            owner.apply_incoming_contact_request(request(waiting, me, 0, 5000));
            owner.apply_incoming_contact_request(request(ignored, me, 0, 6000));
        }
        owner.apply_ignored_sender(ignored);
        let rows = contacts_of(
            &owner,
            &HashMap::new(),
            |_, _| None,
            |_| None,
            |id| *id == legacy,
        );
        assert_eq!(rows.len(), 4);
        let row = |peer| {
            rows.iter()
                .find(|c| c.identity_id == base58(&peer))
                .unwrap()
        };
        for (peer, incoming, outgoing, state) in [
            (legacy, false, false, ContactState::Established),
            (mixed, true, false, ContactState::Established),
            (waiting, true, true, ContactState::Incoming),
            (sent, false, true, ContactState::Outgoing),
        ] {
            let contact = row(peer);
            assert_eq!(contact.received_privately, incoming);
            assert_eq!(contact.sent_privately, outgoing);
            assert_eq!(contact.channel_preparing, peer == mixed);
            assert_eq!(contact.state, state);
        }
        for (peer, ours, theirs) in [(legacy, 1, 2), (mixed, 1, 2), (waiting, 3, 5)] {
            assert_eq!(row(peer).record.you_added, Some(ours));
            assert_eq!(row(peer).record.they_added, Some(theirs));
        }
    }

    /// The payment addresses another wallet published come back from the
    /// profile document byte for byte (evolite shows none of them, and keeps them all).
    #[test]
    fn another_wallets_payment_addresses_are_read_byte_for_byte() {
        use dpp::document::{Document, DocumentV0};
        use dpp::platform_value::Value;
        let core = [vec![0x00], vec![0xC1; 20]].concat();
        let platform = [vec![0x01], vec![0xD2; 20]].concat();
        let shielded = vec![0xE3; 43];
        let properties = [
            ("displayName", Value::Text("Bob".into())),
            ("corePaymentAddress", Value::Bytes(core.clone())),
            ("platformPaymentAddress", Value::Bytes(platform.clone())),
            ("shieldedAddress", Value::Bytes(shielded.clone())),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
        let doc: Document = DocumentV0 {
            properties,
            ..Default::default()
        }
        .into();
        let read = profile_from_document(&doc);
        assert_eq!(read.display_name.as_deref(), Some("Bob"));
        assert_eq!(read.core_payment_address, Some(core));
        assert_eq!(read.platform_payment_address, Some(platform));
        assert_eq!(read.shielded_address, Some(shielded));
    }
    use evolite_api::{Chain, Proof};

    /// A request is held back by what platform-wallet has for the sending identity.
    /// «You added» is our request's time, «They added» theirs — not the other
    /// way round (the mutant: swapped).
    #[test]
    fn a_contacts_two_dates_are_each_sides_request() {
        let (me, them) = (Identifier::from([1; 32]), Identifier::from([2; 32]));
        let request = |from, to, at| {
            platform_wallet::ContactRequest::new(from, to, 0, 0, 0, Vec::new(), 1, at)
        };
        let day = 24 * 3600 * 1000;
        let ours = request(me, them, 15 * day);
        let theirs = request(them, me, 19 * day);
        let contact = platform_wallet::EstablishedContact::new(them, ours, theirs);
        assert_eq!(contact_dates(&contact), (Some(15 * day), Some(19 * day)));
    }

    #[test]
    fn a_contact_stands_by_the_strongest_tie() {
        assert_eq!(
            standing_of(true, true, true),
            Some(ContactState::Established)
        );
        assert_eq!(standing_of(false, true, true), Some(ContactState::Outgoing));
        assert_eq!(
            standing_of(false, false, true),
            Some(ContactState::Incoming)
        );
        assert_eq!(standing_of(false, false, false), None);
    }

    fn op(kind: ActivityKind) -> Activity {
        Activity {
            id: 1,
            kind,
            chain: Chain::Core,
            at: 0,
            amount: 1,
            proof: Proof::ChainLock,
            txid: None,
            fee: None,
            block: None,
            address: None,
            layers: evolite_api::layer::CORE,
            flow: evolite_api::Flow::Out,
            key: String::new(),
            detail: None,
            note: None,
            rate: None,
            tax_transfer: false,
        }
    }

    #[test]
    fn a_strangers_picture_waits_until_the_request_is_accepted() {
        assert!(!fetches_picture(ContactState::Incoming));
        assert!(fetches_picture(ContactState::Established));
        assert!(
            fetches_picture(ContactState::Outgoing),
            "we asked them ourselves"
        );
    }

    #[test]
    fn someone_elses_text_loses_direction_tricks_and_invisible_characters() {
        // "@alice" written backwards behind a right-to-left override, with an Arabic letter
        // that makes the interface reorder the line.
        let spoof = "\u{202e}ecila@\u{202c} \u{0628}";
        assert_eq!(shown(spoof), "ecila@ \u{0628}");
        assert_eq!(shown("a\u{200b}l\u{2066}i\u{feff}ce\u{0007}"), "alice");
        assert_eq!(shown("line one\nline two\t"), "line one\nline two");
        assert_eq!(shown("Grüße, 世界 🎉"), "Grüße, 世界 🎉");
        let profile = DashPayProfile {
            display_name: Some("\u{202e}\u{200f}".into()),
            public_message: Some("hi\u{202e}".into()),
            ..Default::default()
        };
        let shown_profile = profile_of(&profile, None);
        assert_eq!(shown_profile.display, None, "only tricks: nothing to show");
        assert_eq!(shown_profile.about.as_deref(), Some("hi"));
    }

    #[test]
    fn names_payments_to_and_from_contacts() {
        let payees = HashMap::from([("aa", "@alice".to_string()), ("bb", "@bob".to_string())]);
        let named = name_history(
            &payees,
            vec![
                ("aa".into(), op(ActivityKind::Received { from: None })),
                ("bb".into(), op(ActivityKind::Sent { to: String::new() })),
                ("cc".into(), op(ActivityKind::Sent { to: String::new() })),
            ],
        );
        assert_eq!(
            named[0].1.kind,
            ActivityKind::Received {
                from: Some("@alice".into())
            }
        );
        assert_eq!(named[1].1.kind, ActivityKind::Sent { to: "@bob".into() });
        assert_eq!(
            named[2].1.kind,
            ActivityKind::Sent { to: String::new() },
            "not a contact's"
        );
    }
}

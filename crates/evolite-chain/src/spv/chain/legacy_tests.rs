//! Contact payments use the external account independently of the request channel.

use super::addresses::tests::{open_on, store_paths};
use super::*;
use dpp::identity::{Identity, v0::IdentityV0};
use key_wallet::bip32::ChildNumber;
use platform_wallet::changeset::{
    ContactChangeSet, PlatformWalletChangeSet, PlatformWalletPersistence, SentContactRequestKey,
};
use platform_wallet::{
    ContactRequest, EstablishedContact, derive_contact_payment_address, derive_contact_xpub,
};
use zeroize::Zeroizing;

fn identity(id: Identifier) -> Identity {
    Identity::V0(IdentityV0 {
        id,
        public_keys: BTreeMap::new(),
        balance: 0,
        revision: 1,
    })
}

/// Exercise the wallet's actual decryption, legacy fallback and account registration.
/// The two longer forms are local historical layouts, not valid new wire formats.
#[tokio::test(flavor = "multi_thread")]
async fn legacy_contact_keys_pay_only_after_the_external_account_exists() {
    let paths = store_paths("legacy-contact-keys", true);
    let (chain, wallet, keys) = open_on(&paths).await;
    let me = Identifier::from([1; 32]);
    let other = crate::keys_from(&[42; 64]).unwrap();
    let network = crate::network::dash();
    for len in [69, 78, 107] {
        let peer = Identifier::from([len; 32]);
        let key = derive_contact_xpub(&other, network, 0, &peer, &me).unwrap();
        let expected = derive_contact_payment_address(&key.xpub, 0, network).unwrap();
        let bytes = match len {
            69 => key.compact_xpub().to_vec(),
            78 => {
                let mut bip32 = key.xpub;
                bip32.child_number = ChildNumber::Normal { index: 0 };
                bip32.encode()
            }
            _ => key.xpub.encode(),
        };
        assert_eq!(bytes.len(), usize::from(len));
        assert!(matches!(
            chain.contact_address(&wallet, &keys, &me, peer, &[]).await,
            Ok(None)
        ));
        let shared = Zeroizing::new([7; 32]);
        let encrypted =
            platform_encryption::encrypt_extended_public_key(&shared, &[len; 16], &bytes);
        assert!(
            wallet
                .identity()
                .dashpay()
                .register_external_contact_account(&me, &identity(peer), &encrypted, shared)
                .await
                .is_ok(),
            "legacy key registration failed for {len} bytes"
        );
        let address = chain.contact_address(&wallet, &keys, &me, peer, &[]).await;
        assert!(matches!(address, Ok(Some(address)) if address == expected.to_string()));
    }
    drop(wallet);
    chain.stop().await;
}

/// The public requests survive SQLite reload whether the payment account is still
/// being built or has failed permanently. Only the latter needs a new request.
#[tokio::test(flavor = "multi_thread")]
async fn legacy_payment_channel_failure_survives_restart_without_hiding_contacts() {
    let paths = store_paths("legacy-contact-restart", true);
    let (chain, wallet, _) = open_on(&paths).await;
    let id = wallet.wallet_id();
    let me = Identifier::from([1; 32]);
    wallet
        .state_mut()
        .await
        .identity_manager
        .add_identity(identity(me), 0, id, wallet.persister())
        .unwrap();
    let mut contacts = ContactChangeSet::default();
    let broken = Identifier::from([2; 32]);
    let preparing = Identifier::from([3; 32]);
    for peer in [broken, preparing] {
        let request = |from, to| ContactRequest::new(from, to, 4, 5, 0, vec![0; 96], 1, 2000);
        let mut contact = EstablishedContact::new(peer, request(me, peer), request(peer, me));
        contact.payment_channel_broken = peer == broken;
        contacts.established.insert(
            SentContactRequestKey {
                owner_id: me,
                recipient_id: peer,
            },
            contact,
        );
    }
    let store = chain.persister.lock().unwrap().clone().unwrap();
    store
        .store(
            id,
            PlatformWalletChangeSet {
                contacts: Some(contacts),
                ..Default::default()
            },
        )
        .unwrap();
    drop(store);
    drop(wallet);
    chain.stop().await;

    let again = Chain::default();
    again.open_store_only(&paths).await.unwrap();
    let loaded = again.wallet(&id).await.unwrap();
    let mut state = loaded.state_mut().await;
    let owner = state.identity_manager.managed_identity_mut(&me).unwrap();
    let rows = dashpay::contacts_of(owner, &HashMap::new(), |_, _| None, |_| None, |_| false);
    assert_eq!(rows.len(), 2);
    for peer in [broken, preparing] {
        let row = rows
            .iter()
            .find(|row| row.identity_id == dashpay::base58(&peer))
            .unwrap();
        assert_eq!(row.state, evolite_api::ContactState::Established);
        assert_eq!(row.channel_broken, peer == broken);
        assert_eq!(row.channel_preparing, peer == preparing);
        assert!(!row.received_privately && !row.sent_privately);
    }

    // A newer private incoming replaces the unusable half of the same pair.
    // No fresh request is needed from us and the old outgoing date survives.
    let replacement = ContactRequest::new(broken, me, 4, 5, 1, vec![1; 96], 0, 3000);
    assert!(matches!(
        owner.apply_rotated_incoming_request(replacement, loaded.persister()),
        Ok(true)
    ));
    let rows = dashpay::contacts_of(owner, &HashMap::new(), |_, _| None, |_| None, |_| false);
    assert_eq!(rows.len(), 2);
    let renewed = rows
        .iter()
        .find(|row| row.identity_id == dashpay::base58(&broken))
        .unwrap();
    assert!(!renewed.channel_broken);
    assert!(renewed.channel_preparing);
    assert!(renewed.received_privately && !renewed.sent_privately);
    assert_eq!(renewed.record.you_added, Some(2));
    assert_eq!(renewed.record.they_added, Some(3));
    drop(state);
    drop(loaded);
    again.stop().await;
}

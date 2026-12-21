use super::*;
use dpp::identity::{Identity, v0::IdentityV0};

/// Real wallet, stores, account and signer boundary, without starting SPV.
/// A private scan can add our earlier request between checking standing and
/// signing. An ordinary Add must then adopt it rather than rotate its key.
#[tokio::test(flavor = "multi_thread")]
async fn private_contact_recovery_and_freshly_discovered_reply_prevent_a_second_charge() {
    let (chain, wallet, keys, _seed, dir) =
        crate::pool::offline_pool_tests::bound_pool("contacts").await;
    let me = Identifier::from([1; 32]);
    let other = Identifier::from([2; 32]);
    let identity = Identity::V0(IdentityV0 {
        id: me,
        public_keys: BTreeMap::new(),
        balance: 0,
        revision: 0,
    });
    let owner = wallet.wallet_id();
    assert!(
        wallet
            .state_mut()
            .await
            .identity_manager
            .add_identity(identity, 0, owner, wallet.persister())
            .is_ok()
    );
    assert!(supports_private(
        chain.manager().await.unwrap().persistence_capabilities()
    ));
    assert!(
        chain
            .restore_private_payments(&wallet)
            .await
            .is_ok_and(|pairs| pairs.is_empty())
    );
    assert!(
        chain
            .restore_pending_private_contact_requests(&wallet, &keys)
            .await
            .is_ok_and(|pairs| pairs.is_empty())
    );
    assert_eq!(
        chain.private_pair_held(&wallet, &me, &other).await,
        Ok(false)
    );
    let wrong = crate::keys_from(&[92; 64]).unwrap();
    assert_eq!(
        chain
            .restore_pending_private_contact_requests(&wallet, &wrong)
            .await,
        Err(ContactError::Private(Refusal::SeedMismatch))
    );

    let sdk = dash_sdk::SdkBuilder::new(Default::default())
        .with_network(crate::network::dash())
        .with_context_provider(crate::provider::NotYet)
        .with_version(dpp::version::PlatformVersion::latest())
        .build()
        .unwrap();
    let (lock, locked) = tokio::sync::watch::channel(());
    let write = Write {
        wallet: &wallet,
        keys: &keys,
        me: &me,
        other,
        approval: ContactApproval {
            expected: ContactsChannel::Private,
            locked: &locked,
            seed: Some(&|| panic!("must not acquire spend authority")),
        },
    };
    let signer = ContactSigner {
        signer: crate::key_signer::KeySigner::default(),
        sdk: &sdk,
        write: &write,
        route: Route::PrivateSend,
        signed: AtomicBool::new(false),
        adopted: AtomicBool::new(false),
    };
    assert!(signer.check().await.is_ok());
    lock.send_replace(());
    assert!(signer.check().await.is_err());
    assert!(!signer.signed.load(Ordering::Acquire));
    let current = lock.subscribe();
    let write = Write {
        approval: ContactApproval {
            locked: &current,
            ..write.approval
        },
        ..write
    };
    let signer = ContactSigner {
        write: &write,
        ..signer
    };
    let sent = ContactRequest::new(me, other, 0, 0, 0, vec![1; 96], 0, 1);
    {
        let mut state = wallet.state_mut().await;
        let managed = state.identity_manager.managed_identity_mut(&me).unwrap();
        assert!(
            managed
                .add_sent_contact_request(sent, wallet.persister())
                .is_ok()
        );
    }
    assert!(signer.check().await.is_err());
    assert!(!signer.signed.load(Ordering::Acquire));
    assert_eq!(
        signer.outcome(Err(WalletError::WalletLocked)),
        Ok(ContactWrite::Adopted)
    );
    assert_eq!(format!("{signer:?}"), "ContactSigner(hidden)");

    // Both sides may have arrived in the meantime, one public and one private.
    let incoming = ContactRequest::new(other, me, 0, 0, 0, vec![2; 96], 2, 2);
    {
        let mut state = wallet.state_mut().await;
        let managed = state.identity_manager.managed_identity_mut(&me).unwrap();
        assert!(
            managed
                .add_incoming_contact_request(incoming, wallet.persister())
                .is_ok()
        );
    }
    assert_eq!(
        chain
            .accept_contact(
                &wallet,
                &keys,
                ContactApproval {
                    seed: None,
                    ..write.approval
                },
                &me,
                other
            )
            .await,
        Ok(ContactWrite::Adopted)
    );
    assert_eq!(
        chain.private_pair_held(&wallet, &me, &other).await,
        Ok(false)
    );
    drop(signer);
    drop(wallet);
    chain.let_store_go().await;
    let _ = std::fs::remove_dir_all(dir);
}

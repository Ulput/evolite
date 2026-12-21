use super::write::{Route, write_error};
use super::*;
use ContactsChannel::{Private, Public, Unknown};
use std::cell::Cell;

#[test]
fn private_contact_route_never_downgrades_a_payment() {
    assert_eq!(
        (channel(14), channel(15), channel(16)),
        (Public, Private, Private)
    );
    assert_eq!(
        Route::select(Public, Public, None, false),
        Ok(Route::PublicSend)
    );
    assert_eq!(
        Route::select(Public, Public, Some(false), false),
        Ok(Route::PublicAccept)
    );
    assert_eq!(
        Route::select(Private, Private, None, true),
        Ok(Route::PrivateSend)
    );
    for private in [false, true] {
        assert_eq!(
            Route::select(Private, Private, Some(private), private),
            Ok(Route::ReplyInKind { private })
        );
        assert!(Route::select(Private, Private, Some(private), !private).is_err());
    }
    assert!(Route::select(Public, Public, Some(true), false).is_err());
    assert!(Route::select(Private, Private, None, false).is_err());
    for (expected, observed) in [
        (Public, Private),
        (Private, Public),
        (Unknown, Unknown),
        (Private, Unknown),
    ] {
        assert_eq!(
            Route::select(expected, observed, None, false),
            Err(Refusal::Network)
        );
    }
}

#[tokio::test]
async fn private_contact_gates_require_a_proven_legacy_network_without_scanning_it() {
    for route in [Route::PublicSend, Route::PublicAccept] {
        for proven in [false, true] {
            let scanned = Cell::new(false);
            let result = route
                .admit(async { proven }, async |_| {
                    scanned.set(true);
                    Err(Refusal::Unsupported)
                })
                .await;
            assert_eq!(
                result,
                if proven {
                    Ok(())
                } else {
                    Err(Refusal::Network)
                }
            );
            assert!(!scanned.get());
        }
    }
}

#[test]
fn private_contact_support_requires_a_pool_and_atomic_scan_state() {
    use PersistenceCapabilities as Caps;
    for caps in [
        Caps::NONE,
        Caps::ATOMIC_CHANGESETS,
        Caps::PRIVATE_CONTACT_REQUEST_SCAN_STATE,
    ] {
        assert!(!supports_private(caps));
    }
    assert_eq!(
        supports_private(Caps::PRIVATE_CONTACT_SCAN_STATE_RESTART),
        cfg!(feature = "pool")
    );
}

#[cfg(feature = "pool")]
#[tokio::test]
async fn private_contact_legacy_reply_scans_a_nonempty_page_without_private_payment() {
    use dash_sdk::platform::dashpay::PRIVATE_CONTACT_REQUEST_DOCUMENT_TYPE_NAME;
    use platform_wallet::ContactCryptoProvider;

    let (crypto, paths, contract, page) = dashpay::private_tests::private_scan_fixture().await;
    let route = Route::select(Private, Private, Some(false), false).unwrap();
    let scanned = Cell::new(0);
    let signed = Cell::new(0);
    let private_payments = Cell::new(0);
    for failure in [
        Some(Refusal::Unsupported),
        Some(Refusal::StoreNotRead),
        Some(Refusal::Scan),
        None,
    ] {
        let admitted = route
            .run(
                async { panic!("no public downgrade") },
                async |private| {
                    assert!(!private);
                    if let Some(reason) = failure {
                        return Err(reason);
                    }
                    let scan = crypto
                        .scan_private_document_page(
                            &paths,
                            contract,
                            PRIVATE_CONTACT_REQUEST_DOCUMENT_TYPE_NAME,
                            0,
                            &page,
                        )
                        .await
                        .map_err(refusal)?;
                    assert_eq!(scan.received.len(), 2);
                    scanned.set(scan.next_position);
                    Ok(())
                },
                async {
                    signed.set(signed.get() + 1);
                    if route.private_payment() {
                        private_payments.set(private_payments.get() + 1);
                    }
                    Ok(ContactWrite::Public)
                },
            )
            .await;
        assert_eq!(
            admitted,
            failure.map_or(Ok(ContactWrite::Public), |reason| Err(reason.into()))
        );
        assert_eq!(signed.get(), usize::from(failure.is_none()));
    }
    assert_eq!(scanned.get(), 2);
    assert_eq!(private_payments.get(), 0);
}

#[tokio::test]
async fn private_contact_gate_does_not_pay_when_the_pair_is_held_or_readiness_fails() {
    for route in [Route::PrivateSend, Route::ReplyInKind { private: true }] {
        let mut state = PrivateContacts {
            channel: Private,
            supported: true,
            pool_ready: true,
            funded: true,
            restored: true,
            store_read: true,
            ..Default::default()
        };
        let mut payments = 0;
        for failure in [
            Some(Refusal::Persistence),
            Some(Refusal::RestoreFailed),
            None,
            Some(Refusal::PairHeld),
        ] {
            state.failure = failure.filter(|reason| *reason != Refusal::PairHeld);
            let result = route
                .run(
                    async { false },
                    async |private| {
                        assert!(private);
                        state.check("peer", private)
                    },
                    async {
                        payments += 1;
                        Ok(ContactWrite::Pending)
                    },
                )
                .await;
            assert_eq!(
                result,
                failure.map_or(Ok(ContactWrite::Pending), |reason| Err(reason.into()))
            );
            if result.is_ok() {
                state.held.push("peer".into());
            }
        }
        assert_eq!(payments, 1);
    }
}

#[test]
fn private_contact_report_contains_only_progress_and_counts() {
    let report = platform_wallet::PrivateContactSyncReport {
        complete: false,
        next_position: 17,
        read_to_end: vec![Identifier::from([1; 32])],
        unpersisted_identities: vec![Identifier::from([2; 32])],
        ..Default::default()
    };
    assert_eq!(
        PrivateSync::from(report),
        PrivateSync {
            complete: false,
            next_position: 17,
            requests: 0,
            read_to_end: 1,
            unpersisted: 1,
        }
    );
}

#[test]
fn private_contact_uncertain_delivery_outranks_the_nested_endpoint_error() {
    let unknown = || {
        WalletError::Sdk(dash_sdk::Error::StateTransitionResultUnconfirmed(Box::new(
            dash_sdk::Error::Generic("insufficient funds".into()),
        )))
    };
    assert_eq!(
        write_error(unknown(), Route::PrivateSend, true),
        Ok(ContactWrite::Pending)
    );
    for error in [
        resend_error(unknown()),
        write_error(unknown(), Route::PublicSend, true).unwrap_err(),
    ] {
        assert!(
            matches!(error, ContactError::Public(message) if !message.contains("insufficient"))
        );
    }
}

#[test]
fn private_contact_scan_failure_and_post_broadcast_public_failure_are_distinct() {
    for route in [
        Route::PublicSend,
        Route::PublicAccept,
        Route::ReplyInKind { private: false },
    ] {
        let invalid = || WalletError::InvalidIdentityData("synthetic-marker".into());
        assert_eq!(
            write_error(invalid(), route, false),
            Err(ContactError::Private(Refusal::Scan))
        );
        for error in [
            invalid(),
            WalletError::Persistence("synthetic-marker".into()),
        ] {
            assert!(matches!(write_error(error, route, true),
                Err(ContactError::Public(message)) if !message.contains("synthetic-marker")));
        }
    }
}

#[test]
fn private_contact_uncertainty_never_enters_credit_resend() {
    let peer = Identifier::from([1; 32]);
    for (error, reason) in [
        (
            WalletError::PrivateContactRequestPending(peer),
            Refusal::Pending,
        ),
        (
            WalletError::PrivateContactRequestNeedsPrivateReply(peer),
            Refusal::NeedsPrivateReply,
        ),
    ] {
        assert_eq!(resend_error(error), ContactError::Private(reason));
    }
    for (error, reason) in [
        (
            WalletError::SeedMismatch {
                wallet_id: "synthetic-marker".into(),
            },
            Refusal::SeedMismatch,
        ),
        (
            WalletError::PrivateContactStoreNotRead(peer),
            Refusal::StoreNotRead,
        ),
    ] {
        assert_eq!(resend_error(error), ContactError::Private(reason));
    }
    for error in [
        WalletError::InvalidIdentityData("synthetic-marker".into()),
        WalletError::PublicContactRequestUnconfirmed(peer),
    ] {
        assert_eq!(
            resend_error(error),
            ContactError::Public(UNKNOWN_DELIVERY.into())
        );
    }
    for (message, category) in [
        ("IdentityPublicKeyIsDisabled", KEY_REFUSAL),
        ("DuplicateUniqueIndex", "duplicate unique index"),
        ("insufficient credits", "insufficient identity balance"),
    ] {
        let sdk = dash_sdk::Error::Generic(format!("{message}: synthetic-marker"));
        assert_eq!(
            resend_error(WalletError::Sdk(sdk)),
            ContactError::Public(category.into())
        );
    }
    for route in [
        Route::PrivateSend,
        Route::ReplyInKind { private: true },
        Route::ReplyInKind { private: false },
    ] {
        for error in [
            WalletError::PrivateContactRequestPending(peer),
            WalletError::ShieldedBroadcastMaybeDelivered(String::new()),
        ] {
            assert_eq!(write_error(error, route, true), Ok(ContactWrite::Pending));
        }
    }
    for (error, expected) in [
        (
            WalletError::PrivateContactRecoveryUnsupported,
            Refusal::Unsupported,
        ),
        (
            WalletError::PrivateContactStoreNotRead(peer),
            Refusal::StoreNotRead,
        ),
        (
            WalletError::PrivateContactPaymentsNotRestored,
            Refusal::NotRestored,
        ),
        (
            WalletError::PrivateContactRequestNeedsPrivateReply(peer),
            Refusal::NeedsPrivateReply,
        ),
        (
            WalletError::PublicContactRequestUnconfirmed(peer),
            Refusal::PublicPending,
        ),
        (
            WalletError::SeedMismatch {
                wallet_id: String::new(),
            },
            Refusal::SeedMismatch,
        ),
        (
            WalletError::Persistence(String::new()),
            Refusal::Persistence,
        ),
        (WalletError::ShieldedNoUnspentNotes, Refusal::NeedsFunds),
        (
            WalletError::InvalidIdentityData(String::new()),
            Refusal::Scan,
        ),
    ] {
        assert_eq!(refusal(error), expected);
    }
}

/// Keep each SDK endpoint attached to its tested route. A fake network cannot
/// see which concrete PlatformWallet method an adapter invokes.
#[test]
fn private_contact_sdk_adapter_only_replies_in_kind_and_never_auto_accepts() {
    let source = include_str!("write.rs")
        .split_whitespace()
        .collect::<String>();
    let adapter = source.split_once("asyncfnwrite_contact(").unwrap().1;
    let (guard, execute) = adapter.split_once("asyncfnexecute_approved(").unwrap();
    assert!(guard.contains("route.run("));
    assert!(guard.contains("self.check_contact_pair("));
    assert!(guard.contains("self.execute_approved("));
    assert!(!guard.contains("Self::signing("));
    let execute = execute.split_once("asyncfnexecute_contact(").unwrap().1;
    let (public, modern) = execute.split_once("(Route::PrivateSend,None)").unwrap();
    let (send, reply) = modern
        .split_once("(Route::ReplyInKind{private},Some(incoming))")
        .unwrap();
    for method in [
        "send_contact_request_with_external_signer",
        "accept_contact_request_with_external_signer",
    ] {
        assert_eq!(public.matches(method).count(), 1);
        assert!(!modern.contains(method));
    }
    assert_eq!(send.matches(".send_private_contact_request(").count(), 1);
    assert!(send.contains("&coordinator,seed,crate::pool::ACCOUNT,write.me,&write.other,None,AutoAcceptProofSource::None,signer,crypto,&CachedOrchardProver::new()"));
    assert_eq!(
        reply
            .matches(".accept_contact_request_replying_in_kind(")
            .count(),
        1
    );
    assert!(reply.contains(
        "PrivateReplyPayment{coordinator,seed,account:crate::pool::ACCOUNT,prover:&prover"
    ));
    assert!(!source.contains("drain_auto_accept"));
    assert!(!include_str!("../../contacts.rs").contains("drain_auto_accept"));
}

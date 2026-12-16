use super::tests::{registrar, state};
use super::*;
use dashcore::{
    Address, PrivateKey, PubkeyHash, PublicKey,
    bls_sig_utils::{BLSPublicKey, BlsScheme, BlsSkBytes},
    crypto::ecdsa::EcdsaSecretKey,
    transaction::special_transaction::provider_registration::{
        ProviderMasternodeType, ProviderRegistrationPayload,
    },
};
use platform_wallet::masternode::MasternodeListSummary;
use zeroize::Zeroizing;

fn operator() -> [u8; 48] {
    BlsSkBytes::from_bytes([1; 32])
        .as_scheme(BlsScheme::Modern)
        .public_key()
        .unwrap()
        .to_bytes()
}

fn summary(node: Txid, evo: bool) -> MasternodeListSummary {
    MasternodeListSummary {
        pro_tx_hash: node.to_byte_array(),
        service_address: None,
        platform_http_port: None,
        operator_public_key: operator(),
        voting_key_id: [3; 20],
        platform_node_id: None,
        is_valid: true,
        is_evonode: evo,
        has_extended_net_info: false,
    }
}

#[test]
fn owner_wif_and_registration_must_match() {
    let (mut fee, coins) = registrar();
    fee.special_transaction_payload = None;
    let protected = BTreeSet::new();
    let mut view = state(&coins, &protected);
    let private = |n, network| PrivateKey {
        compressed: true,
        network,
        inner: EcdsaSecretKey::from_bytes(&[n; 32]).unwrap(),
    };
    let wif = |n, network| Zeroizing::new(private(n, network).to_wif());
    let owner = PublicKey::new(private(1, Network::Testnet).inner.public_key()).pubkey_hash();
    let payout = Address::p2pkh(
        &PublicKey::new(private(4, Network::Testnet).inner.public_key()),
        Network::Testnet,
    );
    let mut registration = fee.clone();
    let p = ProviderRegistrationPayload::new(
        ProviderMasternodeType::Regular,
        0,
        fee.input[0].previous_output,
        "192.0.2.8:19999".parse().unwrap(),
        owner,
        BLSPublicKey::from_bytes(operator()),
        PubkeyHash::from_byte_array([3; 20]),
        0,
        payout.script_pubkey(),
        fee.hash_inputs(),
        vec![],
        None,
        None,
        None,
    );
    registration.special_transaction_payload = Some(Payload::ProviderRegistrationPayloadType(p));
    let node = registration.txid();
    let list = [summary(node, false)];
    view.target = Some(Target::Registrar {
        node,
        owner: owner.to_byte_array(),
        last_registrar: node,
    });
    let update = RegistrarUpdate {
        operator: BLSPublicKey::from_bytes(operator()),
        voting: PubkeyHash::from_byte_array([8; 20]),
        payout,
    };
    let build = || {
        update
            .unsigned(fee.clone(), &view, &list, &registration, &registration)
            .unwrap()
    };
    let preview = || PreparedPlan::prepare(&build(), &view).unwrap();
    assert_eq!(
        SigningKey::from_owner_wif(wif(1, Network::Mainnet)).err(),
        Some(SigningError::OwnerInput(
            evolite_api::VotingKeyError::OtherNetwork
        ))
    );
    let mut malformed = wif(1, Network::Testnet);
    malformed.push('0');
    assert_eq!(
        SigningKey::from_owner_wif(malformed).err(),
        Some(SigningError::OwnerInput(
            evolite_api::VotingKeyError::NotAKey
        ))
    );
    let key = |n| SigningKey::from_owner_wif(wif(n, Network::Testnet)).unwrap();
    assert_eq!(
        preview().sign_update(build(), &view, key(2)),
        Err(SigningError::WrongKey)
    );
    assert_eq!(
        update.unsigned(fee.clone(), &view, &list, &registration, &build()),
        Err(PlanError::Changed)
    );
    // A partially restored v3 lacks its required collateral and payout data.
    // Reject it before the SDK's infallible txid helper is called in either role.
    let mut incomplete = registration.clone();
    if let Some(Payload::ProviderRegistrationPayloadType(p)) =
        &mut incomplete.special_transaction_payload
    {
        p.version = 3;
    }
    for (proof, latest) in [(&incomplete, &registration), (&registration, &incomplete)] {
        assert_eq!(
            update.unsigned(fee.clone(), &view, &list, proof, latest),
            Err(PlanError::InvalidPayload)
        );
    }
    let mut split = build();
    if let Some(Payload::ProviderUpdateRegistrarPayloadType(p)) =
        &mut split.special_transaction_payload
    {
        p.version = 3;
        p.payouts = Some(Vec::new());
    }
    assert_eq!(
        update.unsigned(fee.clone(), &view, &list, &registration, &split),
        Err(PlanError::InvalidPayload)
    );
    let signed = preview().sign_update(build(), &view, key(1)).unwrap();
    assert!(
        matches!(signed.special_transaction_payload, Some(Payload::ProviderUpdateRegistrarPayloadType(p)) if p.payload_sig.len()==65)
    );
}

#[test]
fn update_rejects_an_unknown_service_or_a_duplicate_node() {
    let (mut fee, coins) = registrar();
    fee.special_transaction_payload = None;
    let protected = BTreeSet::new();
    let mut view = state(&coins, &protected);
    let node = Txid::from_byte_array([5; 32]);
    let payout = Address::p2pkh(
        &PublicKey::new(EcdsaSecretKey::from_bytes(&[4; 32]).unwrap().public_key()),
        Network::Testnet,
    );
    let update = RegistrarUpdate {
        operator: BLSPublicKey::from_bytes(operator()),
        voting: PubkeyHash::from_byte_array([8; 20]),
        payout,
    };
    // The list is checked before the registration history.
    let empty = Transaction {
        version: 3,
        input: vec![],
        output: vec![],
        lock_time: 0,
        special_transaction_payload: None,
    };
    assert_eq!(
        update.unsigned(fee.clone(), &view, &[], &empty, &empty),
        Err(PlanError::NotInVerifiedList)
    );
    let missing = [summary(node, false)];
    assert_eq!(
        update.unsigned(fee.clone(), &view, &missing, &empty, &empty),
        Err(PlanError::NotInVerifiedList)
    );
    assert_eq!(
        update.unsigned(
            fee.clone(),
            &view,
            &[summary(node, false), summary(node, false)],
            &empty,
            &empty
        ),
        Err(PlanError::NotInVerifiedList)
    );
    view.network = Network::Mainnet;
    assert_eq!(
        update.unsigned(fee, &view, &missing, &empty, &empty),
        Err(PlanError::NetworkDisabled)
    );
}

use super::*;
use dashcore::{
    ScriptBuf, TxIn,
    bls_sig_utils::{BLSPublicKey, BLSSignature},
    transaction::special_transaction::{
        provider_update_registrar::ProviderUpdateRegistrarPayload,
        provider_update_revocation::ProviderUpdateRevocationPayload,
        provider_update_service::ProviderUpdateServicePayload,
    },
};

pub(super) fn registrar() -> (Transaction, BTreeMap<OutPoint, TxOut>) {
    let inputs = [(1, 2), (3, 4)].map(|(byte, vout)| TxIn {
        previous_output: OutPoint {
            txid: Txid::from_byte_array([byte; 32]),
            vout,
        },
        ..Default::default()
    });
    let coin = TxOut {
        value: 1000,
        script_pubkey: ScriptBuf::from_bytes(vec![0x51]),
    };
    let available = inputs
        .iter()
        .map(|i| (i.previous_output, coin.clone()))
        .collect();
    let mut tx = Transaction {
        version: 3,
        input: inputs.to_vec(),
        output: vec![coin],
        lock_time: 0,
        special_transaction_payload: None,
    };
    tx.special_transaction_payload = Some(Payload::ProviderUpdateRegistrarPayloadType(
        ProviderUpdateRegistrarPayload::new(
            Txid::from_byte_array([5; 32]),
            0,
            BLSPublicKey::from_bytes([9; 48]),
            dashcore::PubkeyHash::from_byte_array([3; 20]),
            ScriptBuf::from_bytes(vec![0x51]),
            tx.hash_inputs(),
            Vec::new(),
        ),
    ));
    (tx, available)
}

pub(super) fn state<'a>(
    available: &'a BTreeMap<OutPoint, TxOut>,
    protected: &'a BTreeSet<OutPoint>,
) -> PlanState<'a> {
    let node = Txid::from_byte_array([5; 32]);
    PlanState {
        network: Network::Testnet,
        wallet_id: [7; 32],
        available,
        protected,
        target: Some(Target::Registrar {
            node,
            owner: [6; 20],
            last_registrar: node,
        }),
    }
}

#[test]
fn ordered_outpoints_are_hashed_without_a_count() {
    let (mut tx, coins) = registrar();
    let protected = BTreeSet::new();
    let view = state(&coins, &protected);
    // Independent SHA256d of 01*32 || LE32(2) || 03*32 || LE32(4).
    assert_eq!(
        tx.hash_inputs().to_byte_array(),
        [
            109, 132, 220, 42, 86, 78, 73, 111, 100, 102, 17, 116, 36, 72, 51, 20, 102, 197, 228,
            185, 62, 151, 205, 18, 96, 129, 49, 173, 224, 105, 203, 233
        ]
    );
    let plan = PreparedPlan::prepare(&tx, &view).unwrap();
    assert_eq!(plan.fee(), 1000);
    assert_eq!(plan.confirm(tx.clone(), &view).unwrap(), tx);
    tx.input.swap(0, 1);
    assert_eq!(
        PreparedPlan::prepare(&tx, &view).err(),
        Some(PlanError::InvalidInputsHash)
    );
    tx.input.pop();
    assert_eq!(
        PreparedPlan::prepare(&tx, &view).err(),
        Some(PlanError::InvalidInputsHash)
    );
}

#[test]
fn confirm_rechecks_the_current_wallet_and_inputs() {
    let (tx, coins) = registrar();
    let point = tx.input[1].previous_output;
    let protected = BTreeSet::new();
    let mut view = state(&coins, &protected);
    let plan = || PreparedPlan::prepare(&tx, &state(&coins, &protected)).unwrap();
    view.network = Network::Mainnet;
    assert_eq!(
        plan().confirm(tx.clone(), &view),
        Err(PlanError::NetworkDisabled)
    );
    view.network = Network::Testnet;
    view.wallet_id[0] ^= 1;
    assert_eq!(plan().confirm(tx.clone(), &view), Err(PlanError::Changed));
    view.wallet_id[0] ^= 1;
    view.target = None;
    assert_eq!(
        plan().confirm(tx.clone(), &view),
        Err(PlanError::NotInVerifiedList)
    );
    let held = BTreeSet::from([point]);
    assert_eq!(
        plan().confirm(tx.clone(), &state(&coins, &held)),
        Err(PlanError::ProtectedInput)
    );
    let mut changed = coins.clone();
    changed.get_mut(&point).unwrap().value += 1;
    assert_eq!(
        plan().confirm(tx.clone(), &state(&changed, &protected)),
        Err(PlanError::Changed)
    );
    changed.remove(&point);
    assert_eq!(
        plan().confirm(tx.clone(), &state(&changed, &protected)),
        Err(PlanError::UnavailableInput)
    );
}

#[test]
fn only_the_reviewed_unsigned_bytes_can_reach_signing() {
    let (tx, coins) = registrar();
    let protected = BTreeSet::new();
    let view = state(&coins, &protected);
    let confirm = |rebuilt| {
        PreparedPlan::prepare(&tx, &view)
            .unwrap()
            .confirm(rebuilt, &view)
    };
    let mut changed = tx.clone();
    changed.output[0].script_pubkey = ScriptBuf::from_bytes(vec![0x52]);
    assert_eq!(confirm(changed), Err(PlanError::Changed));
    let mut changed = tx.clone();
    changed.input[0].sequence ^= 1;
    assert_eq!(confirm(changed), Err(PlanError::Changed));
    let mut changed = tx.clone();
    changed.output[0].value += 1;
    assert_eq!(confirm(changed), Err(PlanError::Changed));
    let mut changed = tx.clone();
    changed.version = 2;
    assert_eq!(confirm(changed), Err(PlanError::InvalidPayload));
    let mut changed = tx.clone();
    if let Some(Payload::ProviderUpdateRegistrarPayloadType(p)) =
        &mut changed.special_transaction_payload
    {
        p.payload_sig = vec![1];
    }
    assert_eq!(confirm(changed), Err(PlanError::InvalidPayload));
}

#[test]
fn operator_signed_provider_payloads_are_never_prepared() {
    // Service updates and revocations are signed by the operator on the server.
    // This wallet only prepares owner-signed updates and registrations.
    let (base, coins) = registrar();
    let protected = BTreeSet::new();
    let view = state(&coins, &protected);
    let node = Txid::from_byte_array([5; 32]);
    let mut service = base.clone();
    service.special_transaction_payload = Some(Payload::ProviderUpdateServicePayloadType(
        ProviderUpdateServicePayload::new(
            None,
            node,
            "192.0.2.7:19999".parse().unwrap(),
            ScriptBuf::new(),
            service.hash_inputs(),
            None,
            None,
            None,
            BLSSignature::from([0; 96]),
        ),
    ));
    let mut revocation = base;
    revocation.special_transaction_payload = Some(Payload::ProviderUpdateRevocationPayloadType(
        ProviderUpdateRevocationPayload::new(
            node,
            1,
            revocation.hash_inputs(),
            BLSSignature::from([0; 96]),
        ),
    ));
    for tx in [service, revocation] {
        assert_eq!(
            PreparedPlan::prepare(&tx, &view).err(),
            Some(PlanError::InvalidPayload)
        );
    }
}

/// A preview renders the registration transaction without signing any fee input, and a later
/// signing pass refuses a rebuilt transaction whose input, output or payload field changed.
#[tokio::test]
async fn registration_signing_waits_for_the_reviewed_unsigned_bytes() {
    use dashcore::address::Payload as AddressPayload;
    use dashcore::bls_sig_utils::BLSPublicKey;
    use dashcore::transaction::special_transaction::provider_registration::{
        ProviderMasternodeType, ProviderRegistrationPayload,
    };
    use dashcore::{Address, PubkeyHash};
    use key_wallet::wallet::managed_wallet_info::transaction_builder::TransactionSigner;

    let collateral = OutPoint::new(Txid::from_byte_array([0x33; 32]), 2);
    let inputs = [OutPoint::new(Txid::from_byte_array([0x11; 32]), 1)]
        .map(|previous_output| TxIn {
            previous_output,
            ..Default::default()
        })
        .to_vec();
    let available: BTreeMap<OutPoint, TxOut> = inputs
        .iter()
        .map(|input| {
            (
                input.previous_output,
                TxOut {
                    value: 500_000_000,
                    script_pubkey: ScriptBuf::from_bytes(vec![0x51]),
                },
            )
        })
        .collect();
    let protected = BTreeSet::new();
    let mut tx = Transaction {
        version: 3,
        lock_time: 0,
        input: inputs.clone(),
        output: vec![TxOut {
            value: 400_000_000,
            script_pubkey: ScriptBuf::from_bytes(vec![0x51]),
        }],
        special_transaction_payload: None,
    };
    let payout = Address::new(
        Network::Testnet,
        AddressPayload::PubkeyHash(PubkeyHash::from_byte_array([3; 20])),
    );
    tx.special_transaction_payload = Some(Payload::ProviderRegistrationPayloadType(
        ProviderRegistrationPayload::new(
            ProviderMasternodeType::Regular,
            0,
            collateral,
            "1.2.3.4:19999".parse().unwrap(),
            PubkeyHash::from_byte_array([1; 20]),
            BLSPublicKey::from_bytes([9; 48]),
            PubkeyHash::from_byte_array([2; 20]),
            0,
            payout.script_pubkey(),
            tx.hash_inputs(),
            Vec::new(),
            None,
            None,
            None,
        ),
    ));
    let view = || PlanState {
        network: Network::Testnet,
        wallet_id: [7; 32],
        available: &available,
        protected: &protected,
        target: Some(Target::Registration { collateral }),
    };
    let keys = crate::keys_of("abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about").unwrap();

    // The preview leaves fee inputs unsigned.
    let unsigned = UnsignedSigner
        .sign_tx(tx.clone(), Vec::new(), |_| None)
        .await
        .unwrap();
    assert!(unsigned.input.iter().all(|i| i.script_sig.is_empty()));

    let sign = |rebuilt: Transaction| async {
        let signer = PlanSigner::new(&keys, PreparedPlan::prepare(&tx, &view()).unwrap(), view());
        let result = signer.sign_tx(rebuilt, Vec::new(), |_| None).await;
        (result, signer)
    };

    // A collateral signature attached before signing is not part of the reviewed bytes.
    let mut signed_payload = tx.clone();
    if let Some(Payload::ProviderRegistrationPayloadType(payload)) =
        signed_payload.special_transaction_payload.as_mut()
    {
        payload.signature = vec![1; 65];
    }
    let (result, signer) = sign(signed_payload).await;
    assert!(
        result.is_ok(),
        "the same fields with a collateral signature"
    );
    assert!(signer.consumed() && signer.error().is_none());

    let mut changed_output = tx.clone();
    changed_output.output[0].value += 1;
    let mut changed_input = tx.clone();
    changed_input.input[0].sequence ^= 1;
    let mut changed_field = tx.clone();
    if let Some(Payload::ProviderRegistrationPayloadType(payload)) =
        changed_field.special_transaction_payload.as_mut()
    {
        payload.operator_reward += 1;
    }
    for changed in [changed_output, changed_input, changed_field] {
        let (result, signer) = sign(changed).await;
        assert!(result.is_err(), "a changed rebuild must not be signed");
        assert_eq!(signer.error(), Some(PlanError::Changed));
        assert!(signer.consumed(), "confirmation consumed the plan");
    }
}

#[test]
fn unlisted_and_already_held_collateral_are_both_protected() {
    let (tx, coins) = registrar();
    let first = tx.input[0].previous_output;
    let other = tx.input[1].previous_output;
    let protected = protected_outpoints(&BTreeSet::from([first]), &BTreeSet::from([other, first]));
    assert_eq!(protected, BTreeSet::from([first, other]));
    assert_eq!(
        PreparedPlan::prepare(&tx, &state(&coins, &protected)).err(),
        Some(PlanError::ProtectedInput)
    );
}

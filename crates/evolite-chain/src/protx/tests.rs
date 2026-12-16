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

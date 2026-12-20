//! Sign locally with the wallet's signer and the pinned DPP constructor. Nonces
//! and balances are synthetic. This does not run Chain::sign_address_payment.

use std::{collections::BTreeMap, sync::Arc};

use dpp::address_funds::{AddressFundsFeeStrategyStep::DeductFromInput, PlatformAddress};
use dpp::data_contracts::withdrawals_contract::v1::document_types::withdrawal::properties;
use dpp::document::{Document, DocumentV0};
use dpp::identity::core_script::CoreScript;
use dpp::platform_value::Value;
use dpp::secp256k1::{PublicKey, SecretKey};
use dpp::serialization::{PlatformSerializable, Signable};
use dpp::state_transition::address_credit_withdrawal_transition::AddressCreditWithdrawalTransition;
use dpp::state_transition::address_credit_withdrawal_transition::methods::AddressCreditWithdrawalTransitionMethodsV0;
use dpp::state_transition::address_credit_withdrawal_transition::v0::AddressCreditWithdrawalTransitionV0;
use dpp::state_transition::{StateTransition, StateTransitionStructureValidation};
use dpp::withdrawal::Pooling;
use evolite_api::address_plan::{AddressMove, AddressPlan, address_plan};
use key_wallet::dashcore::hashes::{Hash, hash160};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use super::{PlatformVersion, adapter, method, required};
use crate::key_signer::KeySigner;
use crate::outcome::{Effect, Held, Payer};

// Keep SDK errors, addresses, witnesses and serialized objects out of diagnostics.
fn checked<T, E>(result: Result<T, E>, stage: &str) -> T {
    result.unwrap_or_else(|_| panic!("withdrawal failed at {stage}"))
}

fn synthetic_input(signer: &mut KeySigner, slot: u8) -> PlatformAddress {
    let bytes = Zeroizing::new(<[u8; 32]>::from(Sha256::digest([slot])));
    let secret = checked(SecretKey::from_secret_bytes(*bytes), "fixture setup");
    let public = PublicKey::from_secret_key(&secret).serialize();
    let hash = hash160::Hash::hash(&public).to_byte_array();
    signer.add_address_key(hash, *bytes);
    PlatformAddress::P2pkh(hash)
}

// The largest balance comes first in the fixture but last in wire order.
// The fee payer index must refer to the sorted transition inputs.
async fn sign_and_restore(plan: &AddressPlan, pv: &PlatformVersion) -> Held {
    let mut signer = KeySigner::default();
    let mut addresses = [
        synthetic_input(&mut signer, 1),
        synthetic_input(&mut signer, 2),
    ];
    addresses.sort_unstable_by(|a, b| b.cmp(a));
    let inputs: BTreeMap<_, _> = plan
        .inputs
        .iter()
        .map(|&(i, amount)| (addresses[i], (7 + i as u32, amount)))
        .collect();
    let payer = plan.fee_payer.expect("withdrawal fee payer");
    let ordered: Vec<_> = inputs.keys().copied().collect();
    let position = ordered
        .iter()
        .position(|a| *a == addresses[payer])
        .expect("payer among the signed inputs");
    let signed = checked(
        AddressCreditWithdrawalTransition::try_from_inputs_with_signer(
            inputs,
            None,
            vec![DeductFromInput(position as u16)],
            1,
            Pooling::Never,
            CoreScript::new_p2pkh([3; 20]),
            &signer,
            0,
            pv,
        )
        .await,
        "signing",
    );
    drop(signer);
    let original = checked(signed.serialize_to_bytes(), "encoding");
    let held = Held {
        transition: Arc::new(signed),
        payer: Payer::Addresses(ordered),
        amount: plan.receives,
        effect: Effect::Withdrawal {
            document: Default::default(),
        },
        tops_up: None,
    };
    let kept = checked(held.kept(), "keeping");
    drop(held);
    let restored = checked(kept.held(), "restoring");
    let encoded = checked(restored.transition.serialize_to_bytes(), "re-encoding");
    assert!(encoded == original, "signed bytes changed on restore");
    restored
}

fn verify_witnesses(
    signed: &StateTransition,
    withdrawal: &AddressCreditWithdrawalTransitionV0,
    pv: &PlatformVersion,
) {
    let bytes = checked(signed.signable_bytes(), "signed payload");
    let mut changed = signed.clone();
    let StateTransition::AddressCreditWithdrawal(AddressCreditWithdrawalTransition::V0(other)) =
        &mut changed
    else {
        panic!("unexpected transition type");
    };
    let (_, amount) = other.inputs.values_mut().next().expect("signed input");
    *amount += 1_000;
    let altered = checked(changed.signable_bytes(), "changed payload");
    assert!(
        bytes != altered,
        "withdrawal amount absent from signed data"
    );
    assert_eq!(withdrawal.input_witnesses.len(), withdrawal.inputs.len());
    for (input, witness) in withdrawal.inputs.keys().zip(&withdrawal.input_witnesses) {
        checked(
            input.verify_bytes_against_witness(witness, &bytes, pv),
            "witness verification",
        );
        let invalid = input.verify_bytes_against_witness(witness, &altered, pv);
        assert!(
            matches!(invalid, Err(dpp::ProtocolError::AddressWitnessError(_))),
            "expected witness rejection for a different withdrawal amount"
        );
    }
}

// Project only the fields read by DPP's stamped withdrawal conversion. No
// document creation by Drive, inclusion proof or actual payout is implied.
fn check_payout(
    withdrawal: &AddressCreditWithdrawalTransitionV0,
    nominal: u64,
    credited: u64,
    pv: &PlatformVersion,
) {
    let script = withdrawal.output_script.to_bytes();
    // Decode the expected P2PKH script independently of the SDK constructor.
    let mut expected = vec![0x76, 0xa9, 0x14];
    expected.extend_from_slice(&[3; 20]);
    expected.extend_from_slice(&[0x88, 0xac]);
    assert!(script == expected, "different payout script");
    let document = Document::V0(DocumentV0 {
        contract_version: Some(1),
        properties: [
            (properties::AMOUNT.into(), Value::U64(nominal)),
            (
                properties::CORE_FEE_PER_BYTE.into(),
                Value::U32(withdrawal.core_fee_per_byte),
            ),
            (
                properties::OUTPUT_SCRIPT.into(),
                Value::Bytes(script.clone()),
            ),
        ]
        .into(),
        ..Default::default()
    });
    let unlock = checked(
        document.try_into_asset_unlock_base_transaction_info(1, pv),
        "asset unlock conversion",
    );
    let [output] = unlock.output.as_slice() else {
        panic!("expected exactly one Core output");
    };
    assert!(output.script_pubkey.as_bytes() == script.as_slice());
    assert_eq!(unlock.base_payload.fee, 190);
    assert_eq!(output.value, credited);
}

struct Case {
    balances: &'static [u64],
    fixed: Option<u64>,
    inputs: &'static [(u32, u64)],
    payer: u16,
    nominal: u64,
    platform_fee: u64,
    credited_duffs: u64,
}

// Independent expectations for both protocols. The Platform estimate stays
// outside the nominal. DPP withdrawal conversion v1 floors credits to duffs
// before charging the 190-byte Core unlock at one duff per byte.
const CASES: [Case; 3] = [
    Case {
        balances: &[500_000_000],
        fixed: Some(1_190_000),
        inputs: &[(7, 1_190_000)],
        payer: 0,
        nominal: 1_190_000,
        platform_fee: 401_000_000,
        credited_duffs: 1_000,
    },
    Case {
        balances: &[500_000_000],
        fixed: None,
        inputs: &[(7, 99_000_000)],
        payer: 0,
        nominal: 99_000_000,
        platform_fee: 401_000_000,
        credited_duffs: 98_810,
    },
    Case {
        balances: &[500_000_999, 200_000],
        fixed: None,
        inputs: &[(8, 200_000), (7, 98_000_999)],
        payer: 1,
        nominal: 98_200_999,
        platform_fee: 402_000_000,
        credited_duffs: 98_010,
    },
];

async fn check_signed_withdrawals(protocol: u32, signature_version: u16) {
    let pv = adapter(protocol);
    let address = &pv.dpp.state_transitions.address_funds;
    required(method(Some(address.credit_withdrawal), 0));
    let methods = &pv.dpp.document_versions.document_method_versions;
    let conversion = methods.try_into_asset_unlock_base_transaction_info;
    required(method(Some(conversion), 1));
    required(method(
        Some(
            pv.dpp
                .state_transition_method_versions
                .verify_hash_signature,
        ),
        signature_version,
    ));
    for case in CASES {
        let plan = checked(
            address_plan(
                AddressMove::Withdraw,
                case.fixed.unwrap_or_default(),
                case.fixed.is_none(),
                case.balances,
            ),
            "withdrawal plan",
        );
        assert_eq!(plan.fee, case.platform_fee);
        assert_eq!(plan.spent(), case.nominal + case.platform_fee);
        let restored = sign_and_restore(&plan, pv).await;
        let signed = restored.transition.as_ref();
        let StateTransition::AddressCreditWithdrawal(AddressCreditWithdrawalTransition::V0(w)) =
            signed
        else {
            panic!("expected an address credit withdrawal");
        };
        assert!(w.validate_structure(pv).is_valid(), "invalid structure");
        assert!(w.output.is_none(), "unexpected Platform change");
        let Payer::Addresses(payers) = &restored.payer else {
            panic!("expected address inputs after restore");
        };
        assert!(w.inputs.keys().eq(payers.iter()), "payer order changed");
        assert_eq!(w.core_fee_per_byte, 1);
        assert_eq!(w.pooling, Pooling::Never);
        assert_eq!(w.user_fee_increase, 0);
        assert_eq!(w.fee_strategy, [DeductFromInput(case.payer)]);
        assert!(w.inputs.values().eq(case.inputs.iter()), "inputs changed");
        let nominal: u64 = w.inputs.values().map(|(_, amount)| amount).sum();
        assert_eq!(nominal, case.nominal);
        assert_eq!(restored.amount, nominal);
        verify_witnesses(signed, w, pv);
        check_payout(w, nominal, case.credited_duffs, pv);
    }
}

#[tokio::test]
async fn pv15_signed_withdrawal_keeps_nominal_and_core_payout() {
    check_signed_withdrawals(15, 1).await;
}

#[tokio::test]
async fn pv14_signed_withdrawal_keeps_nominal_and_core_payout() {
    check_signed_withdrawals(14, 0).await;
}

//! Testnet fixtures from rust-dashcore 3905d948, provider_registration.rs:932 and :1138.
//! Only the published transaction bytes, public fields, and existing signature are used.
use super::registration_claim;
use key_wallet::dashcore::{
    Address, Network, OutPoint, PubkeyHash, ScriptBuf, Transaction, Txid,
    blockdata::transaction::special_transaction::provider_registration::{
        ProviderMasternodeType, ProviderRegistrationPayload,
    },
    bls_sig_utils::BLSPublicKey,
    consensus::{deserialize, serialize},
    sign_message::{from_base64, from_slice, is_signed_by_address, signed_msg_hash},
    transaction::TransactionPayload::ProviderRegistrationPayloadType,
};

fn bytes(hex: &str) -> Vec<u8> {
    let hex = hex.trim();
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect()
}

fn rebuild(
    raw: &str,
    txid: &str,
    inputs_hash: &str,
    service: &str,
    collateral: OutPoint,
    payout: &str,
    signature: Vec<u8>,
) -> Transaction {
    let wire = bytes(raw);
    let mut tx: Transaction = deserialize(&wire).unwrap();
    assert_eq!(tx.version, 3);
    assert_eq!(tx.txid().to_string(), txid);
    assert_eq!(
        tx.hash_inputs().to_byte_array().as_slice(),
        bytes(inputs_hash)
    );

    let mut payload = ProviderRegistrationPayload::new(
        ProviderMasternodeType::Regular, 0, collateral, service.parse().unwrap(),
        PubkeyHash::from_byte_array(bytes("3dd03f9ec192b5f275a433bfc90f468ee1a3eb4c").try_into().unwrap()),
        BLSPublicKey::from_hex("157b10706659e25eb362b5d902d809f9160b1688e201ee6e94b40f9b5062d7074683ef05a2d5efb7793c47059c878dfa").unwrap(),
        PubkeyHash::from_byte_array(bytes("d38a30fafe61575db40f05ab0a08d55119b0aad3").try_into().unwrap()),
        0, ScriptBuf::from_bytes(bytes(payout)), tx.hash_inputs(), signature, None, None, None,
    );
    payload.version = 1;
    tx.special_transaction_payload = Some(ProviderRegistrationPayloadType(payload));
    assert_eq!(serialize(&tx), wire);
    tx
}

#[test]
fn registration_external_v1_matches_wire_and_collateral_signer() {
    let collateral = OutPoint::new(
        "58ab8ba7dce591c745f8b78ee49156d13277fff20880855f7cda501705439aca"
            .parse()
            .unwrap(),
        0,
    );
    let compact = from_base64(
        "H7N+ScH/K4BXcTk5pVE+bnEacc/y5RfmIk33JO11Cu8bf5rZ7GErSnJQIy4eQA2nGKlQHh2aVWVSbksf9owCh2M=",
    )
    .unwrap();
    let mut tx = rebuild(
        include_str!("pro_reg_tx_v1_external.hex"),
        "e65f550356250100513aa9c260400562ac8ee1b93ae1cc1214cc9f6830227b51",
        "3477990b757387cb0406168c2720acf55f83603736a314a37d01b135b873a27b",
        "[::ffff:1.2.5.6]:19999",
        collateral,
        "76a9144fbc8fb6e11e253d77e5a9c987418e89cf4a63d288ac",
        compact.as_bytes().to_vec(),
    );
    assert_eq!(
        registration_claim(&tx),
        Ok(Some((tx.txid().to_byte_array(), collateral)))
    );
    let Some(ProviderRegistrationPayloadType(reg)) = &tx.special_transaction_payload else {
        panic!("expected ProRegTx");
    };
    let message = reg.payload_collateral_string(Network::Testnet).unwrap();
    assert_eq!(
        message,
        "yTb47qEBpNmgXvYYsHEN4nh8yJwa5iC4Cs|0|yRxHYGLf9G4UVYdtAoB2iAzR3sxxVaZB6y|yfbxyP4ctRJR1rs3A8C3PdXA4Wtcrw7zTi|71e973f79003accd202b9a2ab2613ac6ced601b26684e82f561f6684fef2f102"
    );
    let digest = signed_msg_hash(&message);
    // Public address of the external collateral in the upstream fixture.
    let address = "yeNVS6tFeQNXJVkjv6nm6gb7PtTERV5dGh"
        .parse::<Address<_>>()
        .unwrap()
        .require_network(Network::Testnet)
        .unwrap();
    let signature = from_slice(&reg.signature).unwrap();
    assert!(is_signed_by_address(&signature, &address, digest).unwrap());
    assert!(
        !is_signed_by_address(
            &signature,
            &reg.payout_address(Network::Testnet).unwrap(),
            digest
        )
        .unwrap()
    );
    let mut altered = reg.signature.clone();
    altered[32] ^= 1;
    assert!(
        !is_signed_by_address(&from_slice(&altered).unwrap(), &address, digest).unwrap_or(false)
    );
    let mut changed = reg.clone();
    changed.collateral_outpoint.vout += 1;
    let message = changed.payload_collateral_string(Network::Testnet).unwrap();
    assert!(!is_signed_by_address(&signature, &address, signed_msg_hash(&message)).unwrap());

    changed = reg.clone();
    tx.input[0].previous_output.vout += 1;
    assert_ne!(tx.hash_inputs(), changed.inputs_hash);
    changed.inputs_hash = tx.hash_inputs();
    let message = changed.payload_collateral_string(Network::Testnet).unwrap();
    assert!(!is_signed_by_address(&signature, &address, signed_msg_hash(&message)).unwrap());
}

#[test]
fn registration_internal_v1_matches_wire_and_resolves_own_output() {
    let txid: Txid = "717d2d4a7d583da184872f4a07e35d897a1be9dd9875b4c017c81cf772e36694"
        .parse()
        .unwrap();
    let mut tx = rebuild(
        include_str!("pro_reg_tx_v1_internal.hex"),
        &txid.to_string(),
        "14b33f2231f0df567e0dfb12899c893f5d2d05f6dcc7d9c8c27b68a71191c754",
        "[::ffff:1.1.1.1]:19999",
        OutPoint::new(Txid::from_byte_array([0; 32]), 0),
        "76a9143795a62df2eb953c1d08bc996d4089ee5d67e28b88ac",
        Vec::new(),
    );
    assert_eq!(
        registration_claim(&tx),
        Ok(Some((txid.to_byte_array(), OutPoint::new(txid, 0))))
    );
    assert_eq!(tx.output[0].value, 100_000_000_000);
    assert_eq!(tx.input.len(), 3);
    let committed_inputs = tx.hash_inputs();
    tx.input.swap(0, 1);
    assert_ne!(tx.hash_inputs(), committed_inputs);
}

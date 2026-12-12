use super::*;
use key_wallet::dashcore::{TxIn, Txid, address::Payload};

fn outpoint(byte: u8, vout: u32) -> OutPoint {
    OutPoint::new(Txid::from_byte_array([byte; 32]), vout)
}

fn example() -> (PreparedCollateral, RegistrationFields, Transaction) {
    let prepared = PreparedCollateral {
        outpoint: outpoint(0x33, 2),
        script: ScriptBuf::new_p2pkh(&PubkeyHash::from_byte_array([4; 20])),
        amount: collateral_amount(MasternodeKind::Regular),
    };
    // The compressed BLS12-381 G1 generator.
    let operator = BLSPublicKey::from_hex(
        "97f1d3a73197d7942695638c4fa9ac0fc3688c4f9774b905a14e3a3f171bac586c55e83ff97a1aeffb3af00adb22c6bb",
    ).unwrap();
    let fields = RegistrationFields {
        owner: PubkeyHash::from_byte_array([1; 20]),
        voting: PubkeyHash::from_byte_array([2; 20]),
        operator,
        operator_reward: 250,
        payout: Address::new(
            Network::Testnet,
            Payload::PubkeyHash(PubkeyHash::from_byte_array([3; 20])),
        ),
        service: "1.2.3.4:19999".parse().unwrap(),
        platform: None,
    };
    let plan = Transaction {
        version: 3,
        lock_time: 0,
        input: [outpoint(0x11, 1), outpoint(0x22, 0)]
            .map(|previous_output| TxIn {
                previous_output,
                ..Default::default()
            })
            .to_vec(),
        output: Vec::new(),
        special_transaction_payload: None,
    };
    (prepared, fields, plan)
}

#[test]
fn registration_builds_the_v2_collateral_messages_for_regular_and_evo() {
    let (mut prepared, mut fields, plan) = example();
    // Independently encoded from Core's CProRegTx serialization and MakeSignString.
    // These synthetic field vectors also exercise the ordering of both fee inputs.
    let prefix = "yLbNV3FZZcU6f7P32Yzzwcbz6gpudmWgkx|250|yLQkj9a5TNjotA96dLkkEuc67JzLvi9DbJ|yLW4c6QpWVbxGdm4pwssbG736zudM2Mxrw|";
    for (kind, expected_hash) in [
        (
            MasternodeKind::Regular,
            "bc42a8e91f203b4103e9c1e9b9e6354ef5c81974123e868dcb3f0c1c348cb5ce",
        ),
        (
            MasternodeKind::Evonode,
            "1f7a4614a7f2ed4b5793f064a434a3d41309e5219a4f532099deaeb243e20550",
        ),
    ] {
        if kind == MasternodeKind::Evonode {
            prepared.amount = collateral_amount(kind);
            fields.platform = Some(EvoService {
                node_id: PlatformNodeId::from_byte_array([5; 20]),
                p2p_port: 22000,
                http_port: 1443,
            });
        }
        let payload = fields.payload(&prepared, &plan).unwrap();
        assert_eq!(payload.version, 2);
        assert!(payload.signature.is_empty());
        assert_eq!(payload.collateral_outpoint, prepared.outpoint);
        assert_eq!(
            payload.payload_collateral_string(Network::Testnet).unwrap(),
            format!("{prefix}{expected_hash}")
        );
    }
}

#[test]
fn registration_keeps_its_collateral_out_of_fee_inputs() {
    let (prepared, fields, mut plan) = example();
    plan.input[0].previous_output = prepared.outpoint;
    assert_eq!(
        fields.payload(&prepared, &plan),
        Err(RegistrationError::InvalidFeeInputs)
    );
}

#[test]
fn registration_refuses_an_invalid_operator_key_or_reused_payout_key() {
    let (prepared, mut fields, plan) = example();
    fields.payout = Address::new(Network::Testnet, Payload::PubkeyHash(fields.voting));
    assert_eq!(
        fields.payload(&prepared, &plan),
        Err(RegistrationError::InvalidPayout)
    );
    fields.operator = BLSPublicKey::from_bytes([0xff; 48]);
    assert_eq!(
        fields.payload(&prepared, &plan),
        Err(RegistrationError::InvalidKeys)
    );
}

#[test]
fn registration_checks_the_compact_signature_against_the_funded_key_and_payload() {
    use key_wallet::dashcore::{PublicKey, sign_message::to_base64};
    use std::str::FromStr;
    let (mut prepared, fields, plan) = example();
    let mut seed = zeroize::Zeroizing::new([0; 64]);
    getrandom::fill(seed.as_mut_slice()).unwrap();
    let key = crate::keys_from(&seed)
        .unwrap()
        .derive_private_key(&key_wallet::DerivationPath::from_str("m/44'/1'/0'/0/0").unwrap())
        .unwrap();
    let public = PublicKey {
        inner: key.public_key(),
        compressed: true,
    };
    prepared.script = Address::p2pkh(&public, Network::Testnet).script_pubkey();
    let payload = fields.payload(&prepared, &plan).unwrap();
    let message = payload.payload_collateral_string(Network::Testnet).unwrap();
    let signature = to_base64(key.sign_recoverable(signed_msg_hash(&message).as_byte_array()));
    assert_eq!(
        prepared
            .with_testnet_signature(payload.clone(), &signature)
            .unwrap()
            .signature
            .len(),
        65
    );
    let mut changed = payload.clone();
    changed.operator_reward += 1;
    assert_eq!(
        prepared.with_testnet_signature(changed, &signature),
        Err(RegistrationError::InvalidCollateralSignature)
    );
    prepared.script = ScriptBuf::new_p2pkh(&PubkeyHash::from_byte_array([9; 20]));
    assert_eq!(
        prepared.with_testnet_signature(payload, &signature),
        Err(RegistrationError::InvalidCollateralSignature)
    );
}

use super::*;
use key_wallet::dashcore::{TxIn, Txid, address::Payload};

fn outpoint(byte: u8, vout: u32) -> OutPoint {
    OutPoint::new(Txid::from_byte_array([byte; 32]), vout)
}

fn example() -> (PreparedCollateral, RegistrationFields, Transaction) {
    let prepared = PreparedCollateral {
        wallet_id: [7; 32],
        outpoint: outpoint(0x33, 2),
        script: ScriptBuf::new_p2pkh(&PubkeyHash::from_byte_array([4; 20])),
        amount: collateral_amount(MasternodeKind::Regular),
    };
    // The compressed BLS12-381 G1 generator.
    let operator = BLSPublicKey::from_hex(
        "97f1d3a73197d7942695638c4fa9ac0fc3688c4f9774b905a14e3a3f171bac586c55e83ff97a1aeffb3af00adb22c6bb",
    ).unwrap();
    let fields = RegistrationFields {
        wallet_id: prepared.wallet_id,
        collateral_script: prepared.script.clone(),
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
    plan.input[0].previous_output = plan.input[1].previous_output;
    assert_eq!(
        fields.payload(&prepared, &plan),
        Err(RegistrationError::InvalidFeeInputs)
    );
    plan.input[0].previous_output = OutPoint::null();
    assert_eq!(
        fields.payload(&prepared, &plan),
        Err(RegistrationError::InvalidFeeInputs)
    );
    plan.input[0].previous_output = prepared.outpoint;
    assert_eq!(
        fields.payload(&prepared, &plan),
        Err(RegistrationError::InvalidFeeInputs)
    );
}

#[test]
fn registration_refuses_collateral_prepared_for_a_different_draft_or_wallet() {
    let (mut prepared, fields, plan) = example();
    prepared.wallet_id[0] ^= 1;
    assert_eq!(
        fields.payload(&prepared, &plan),
        Err(RegistrationError::Collateral(CollateralError::Unavailable))
    );
    prepared.wallet_id = fields.wallet_id;
    prepared.script = ScriptBuf::new_p2pkh(&PubkeyHash::from_byte_array([8; 20]));
    assert_eq!(
        fields.payload(&prepared, &plan),
        Err(RegistrationError::Collateral(CollateralError::Unavailable))
    );
}

#[test]
fn registration_accepts_distinct_platform_ports_on_testnet() {
    let (mut prepared, mut fields, plan) = example();
    fields.platform = Some(EvoService {
        node_id: PlatformNodeId::from_byte_array([5; 20]),
        p2p_port: 26656,
        http_port: 443,
    });
    prepared.amount = collateral_amount(MasternodeKind::Evonode);
    let payload = fields.payload(&prepared, &plan).unwrap();
    assert_eq!(payload.platform_p2p_port, Some(26656));
    assert_eq!(payload.platform_http_port, Some(443));
}

#[test]
fn registration_rechecks_the_current_wallet_outputs_when_building_the_payload() {
    use key_wallet::dashcore::{PublicKey, TxOut};
    use key_wallet::wallet::initialization::WalletAccountCreationOptions;
    use key_wallet::wallet::managed_wallet_info::wallet_info_interface::WalletInfoInterface;
    use std::str::FromStr;
    let (_, mut fields, plan) = example();
    let mut seed = zeroize::Zeroizing::new([0; 64]);
    getrandom::fill(seed.as_mut_slice()).unwrap();
    let keys = key_wallet::Wallet::from_seed_bytes(
        *seed,
        Network::Testnet,
        WalletAccountCreationOptions::Default,
    )
    .unwrap();
    let key = keys
        .derive_private_key(&key_wallet::DerivationPath::from_str("m/44'/1'/0'/0/0").unwrap())
        .unwrap();
    let destination = Address::p2pkh(
        &PublicKey {
            inner: key.public_key(),
            compressed: true,
        },
        Network::Testnet,
    );
    let kind = MasternodeKind::Regular;
    let output = TxOut {
        value: collateral_amount(kind),
        script_pubkey: destination.script_pubkey(),
    };
    let funding = Transaction {
        version: 2,
        input: vec![],
        output: vec![output.clone()],
        lock_time: 0,
        special_transaction_payload: None,
    };
    let prepared =
        PreparedCollateral::from_payment(keys.compute_wallet_id(), kind, &destination, &funding)
            .unwrap();
    let outpoint = OutPoint::new(funding.txid(), 0);
    fields.wallet_id = prepared.wallet_id;
    fields.collateral_script = prepared.script.clone();
    let mut coin = key_wallet::Utxo::new(outpoint, output, destination, 11, false);
    coin.is_confirmed = true;
    let mut wallet = ManagedWalletInfo::from_wallet(&keys, 0);
    wallet
        .accounts_mut()
        .standard_bip44_accounts
        .get_mut(&0)
        .unwrap()
        .utxos
        .insert(outpoint, coin);
    let build = |wallet: &ManagedWalletInfo, height, claimed: &BTreeSet<OutPoint>| {
        fields.unsigned_testnet_payload(&prepared, wallet, height, claimed, &plan)
    };
    let none = BTreeSet::new();
    assert_eq!(
        super::super::owned_collateral_candidates(&wallet, kind, 11, &none)
            .into_keys()
            .collect::<Vec<_>>(),
        vec![outpoint]
    );
    assert!(super::super::owned_collateral_candidates(&wallet, kind, 0, &none).is_empty());
    assert!(
        super::super::owned_collateral_candidates(&wallet, MasternodeKind::Evonode, 11, &none)
            .is_empty()
    );
    assert!(
        super::super::owned_collateral_candidates(&wallet, kind, 11, &BTreeSet::from([outpoint]))
            .is_empty()
    );
    assert_eq!(
        build(&wallet, 11, &none).unwrap().collateral_outpoint,
        outpoint
    );
    assert_eq!(
        build(&wallet, 10, &none),
        Err(RegistrationError::Collateral(CollateralError::Unconfirmed))
    );
    assert_eq!(
        build(&wallet, 11, &BTreeSet::from([outpoint])),
        Err(RegistrationError::Collateral(
            CollateralError::AlreadyClaimed
        ))
    );
    // A duplicated wallet record may disagree on the lock after a restore.
    let mut second_view = wallet.accounts().standard_bip44_accounts[&0].clone();
    second_view.utxos.get_mut(&outpoint).unwrap().is_locked = true;
    wallet
        .accounts_mut()
        .standard_bip32_accounts
        .insert(0, second_view);
    assert!(super::super::owned_collateral_candidates(&wallet, kind, 11, &none).is_empty());
    wallet.accounts_mut().standard_bip32_accounts.remove(&0);
    wallet
        .accounts_mut()
        .standard_bip44_accounts
        .get_mut(&0)
        .unwrap()
        .utxos
        .remove(&outpoint);
    assert_eq!(
        build(&wallet, 11, &none),
        Err(RegistrationError::Collateral(CollateralError::Unavailable))
    );
    let mainnet = ManagedWalletInfo::new(Network::Mainnet, [8; 32]);
    assert_eq!(
        build(&mainnet, 11, &none),
        Err(RegistrationError::WrongNetwork)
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
    let (mut prepared, mut fields, plan) = example();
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
    fields.collateral_script = prepared.script.clone();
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

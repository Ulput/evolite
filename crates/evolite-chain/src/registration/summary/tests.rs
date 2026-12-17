use super::*;
use key_wallet::dashcore::{ScriptBuf, Txid, address::Payload};

fn fixture(kind: MasternodeKind) -> (RegistrationCandidates, RegistrationInput, RegistrationKeys) {
    let wallet = crate::keys_from(&[19; 64]).unwrap();
    let keys = RegistrationKeys::from_wallet(&wallet, kind, 7).unwrap();
    let outpoint = OutPoint {
        txid: Txid::from_byte_array([3; 32]),
        vout: 2,
    };
    let input = RegistrationInput {
        wallet_id: wallet.compute_wallet_id(),
        kind,
        collateral: outpoint,
        provider_index: 7,
        service: "1.2.3.4:19999".parse().unwrap(),
        platform_ports: (kind == MasternodeKind::Evonode).then_some((26656, 443)),
        payout: Address::new(
            Network::Testnet,
            Payload::PubkeyHash(PubkeyHash::from_byte_array([5; 20])),
        ),
        operator_reward: 250,
    };
    let prepared = PreparedCollateral {
        wallet_id: input.wallet_id,
        outpoint,
        script: ScriptBuf::new_p2pkh(&PubkeyHash::from_byte_array([6; 20])),
        amount: super::super::collateral_amount(kind),
    };
    let candidates = RegistrationCandidates {
        height: 11,
        outputs: BTreeMap::from([(outpoint, prepared)]),
        nodes: Vec::new(),
        owners: BTreeSet::new(),
    };
    (candidates, input, keys)
}

fn node() -> MasternodeListSummary {
    MasternodeListSummary {
        pro_tx_hash: [1; 32],
        service_address: None,
        platform_http_port: None,
        operator_public_key: [0; 48],
        voting_key_id: [0; 20],
        platform_node_id: None,
        is_valid: false,
        is_evonode: false,
        has_extended_net_info: true,
    }
}

#[test]
fn registration_summary_uses_selected_output_and_public_roles_without_a_fee_plan() {
    for kind in [MasternodeKind::Regular, MasternodeKind::Evonode] {
        let (mut candidates, input, keys) = fixture(kind);
        candidates.nodes.push(node().into());
        let expected = input.clone();
        let review = candidates.review(input, keys.clone()).unwrap();
        assert_eq!(review.input(), &expected);
        assert_eq!(review.keys(), &keys);
        assert_eq!(
            review.keys().platform_node_id().is_some(),
            kind == MasternodeKind::Evonode
        );
        assert_eq!(
            review.collateral_amount(),
            super::super::collateral_amount(kind)
        );
        assert_eq!(review.checked_height(), 11);
        assert!(review.has_unchecked_service_addresses());
    }
}

#[test]
fn registration_summary_rechecks_collateral_service_and_payout_before_any_fee_plan() {
    let (c, mut i, keys) = fixture(MasternodeKind::Regular);
    i.collateral.vout += 1;
    assert_eq!(
        c.review(i, keys).unwrap_err(),
        RegistrationError::Collateral(CollateralError::Unavailable).into()
    );
    let (c, mut i, keys) = fixture(MasternodeKind::Regular);
    i.platform_ports = Some((26656, 443));
    assert_eq!(
        c.review(i, keys).unwrap_err(),
        RegistrationError::InvalidService.into()
    );
    let (c, mut i, keys) = fixture(MasternodeKind::Evonode);
    i.platform_ports = Some((443, 443));
    assert_eq!(
        c.review(i, keys).unwrap_err(),
        RegistrationError::InvalidService.into()
    );
    let (c, mut i, keys) = fixture(MasternodeKind::Regular);
    i.operator_reward = 10_001;
    assert_eq!(
        c.review(i, keys).unwrap_err(),
        RegistrationError::InvalidPayout.into()
    );
}

#[test]
fn registration_summary_refuses_proven_registry_conflicts() {
    let (mut c, i, keys) = fixture(MasternodeKind::Regular);
    c.owners.insert(keys.owner);
    assert_eq!(
        c.review(i, keys).unwrap_err(),
        RegistrationSummaryError::OwnerInUse
    );
    let (mut c, i, keys) = fixture(MasternodeKind::Regular);
    c.nodes.push(
        MasternodeListSummary {
            operator_public_key: keys.operator.to_bytes(),
            ..node()
        }
        .into(),
    );
    assert_eq!(
        c.review(i, keys).unwrap_err(),
        RegistrationSummaryError::OperatorEncodingConflict
    );
    let (mut c, i, keys) = fixture(MasternodeKind::Regular);
    c.nodes.push(
        MasternodeListSummary {
            service_address: Some("[::ffff:1.2.3.4]:19999".parse().unwrap()),
            ..node()
        }
        .into(),
    );
    assert_eq!(
        c.review(i, keys).unwrap_err(),
        RegistrationSummaryError::ServiceInUse
    );
    let (mut c, i, keys) = fixture(MasternodeKind::Evonode);
    c.nodes.push(
        MasternodeListSummary {
            platform_node_id: keys.platform_node_id().map(|id| id.to_byte_array()),
            ..node()
        }
        .into(),
    );
    assert_eq!(
        c.review(i, keys).unwrap_err(),
        RegistrationSummaryError::PlatformIdInUse
    );
}

fn mined_registration() -> ProviderRegistrationPayload {
    use key_wallet::dashcore::{
        Transaction, consensus::deserialize, transaction::TransactionPayload,
    };
    let hex = include_str!("../../spv/chain/vectors/pro_reg_tx_v3_one_payout.hex").trim();
    let bytes: Vec<_> = (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect();
    let tx: Transaction = deserialize(&bytes).unwrap();
    let Some(TransactionPayload::ProviderRegistrationPayloadType(reg)) =
        tx.special_transaction_payload
    else {
        panic!("expected registration vector")
    };
    reg
}

#[test]
fn registration_summary_rejects_the_second_share_owner_from_active_or_pending_history() {
    use key_wallet::dashcore::blockdata::transaction::special_transaction::provider_registration::CollateralShare;
    for pending in [false, true] {
        let (mut c, input, keys) = fixture(MasternodeKind::Regular);
        let mut reg = mined_registration();
        let shares = &mut reg.shared_collateral.as_mut().unwrap().shares;
        let part = |owner_key_hash| CollateralShare {
            amount: 50_000_000_000,
            script_refund: ScriptBuf::new_p2pkh(&owner_key_hash),
            script_reward: ScriptBuf::new_p2pkh(&owner_key_hash),
            owner_key_hash,
        };
        shares.extend([part(PubkeyHash::from_byte_array([8; 20])), part(keys.owner)]);
        c.record_registration(&reg, pending);
        assert_eq!(
            c.review(input, keys).unwrap_err(),
            RegistrationSummaryError::OwnerInUse
        );
    }
}

#[test]
fn registration_summary_rejects_pending_service_platform_and_operator_from_history() {
    let (mut c, input, keys) = fixture(MasternodeKind::Evonode);
    let mut reg = mined_registration();
    reg.platform_node_id = keys.platform_node_id();
    c.record_registration(&reg, true);
    assert_eq!(
        c.review(input, keys).unwrap_err(),
        RegistrationSummaryError::PlatformIdInUse
    );

    let (mut c, input, keys) = fixture(MasternodeKind::Regular);
    let mut reg = mined_registration();
    reg.service_address = MasternodeNetInfo::Legacy(input.service.into());
    c.record_registration(&reg, true);
    assert_eq!(
        c.review(input, keys).unwrap_err(),
        RegistrationSummaryError::ServiceInUse
    );

    let (mut c, input, keys) = fixture(MasternodeKind::Regular);
    let mut reg = mined_registration();
    reg.operator_public_key = keys.operator;
    c.record_registration(&reg, true);
    assert_eq!(
        c.review(input, keys).unwrap_err(),
        RegistrationSummaryError::OperatorInUse
    );
}

#[test]
fn registration_summary_rejects_a_voting_key_used_by_a_listed_or_pending_node() {
    let (mut c, input, keys) = fixture(MasternodeKind::Regular);
    c.nodes.push(
        MasternodeListSummary {
            voting_key_id: keys.voting.to_byte_array(),
            ..node()
        }
        .into(),
    );
    assert_eq!(
        c.review(input, keys).unwrap_err(),
        RegistrationSummaryError::VotingKeyInUse
    );

    let (mut c, input, keys) = fixture(MasternodeKind::Regular);
    let mut reg = mined_registration();
    reg.voting_key_hash = keys.voting;
    c.record_registration(&reg, true);
    assert_eq!(
        c.review(input, keys).unwrap_err(),
        RegistrationSummaryError::VotingKeyInUse
    );
}

#[test]
fn registration_summary_accepts_a_distinct_voting_key() {
    let (mut c, input, keys) = fixture(MasternodeKind::Regular);
    c.nodes.push(
        MasternodeListSummary {
            voting_key_id: [0x42; 20],
            ..node()
        }
        .into(),
    );
    assert!(c.review(input.clone(), keys.clone()).is_ok());

    let (mut c, input, keys) = fixture(MasternodeKind::Evonode);
    let mut reg = mined_registration();
    reg.voting_key_hash = PubkeyHash::from_byte_array([0x42; 20]);
    reg.platform_node_id = None;
    c.record_registration(&reg, true);
    assert!(c.review(input, keys).is_ok());
}

#[test]
fn registration_summary_detects_a_basic_operator_key_in_a_legacy_list_entry() {
    let (mut c, input, keys) = fixture(MasternodeKind::Regular);
    let legacy = BLSPublicKey::from(
        keys.operator
            .as_scheme(BlsScheme::Modern)
            .reencode(BlsScheme::Legacy)
            .unwrap(),
    )
    .to_bytes();
    c.nodes.push(
        MasternodeListSummary {
            operator_public_key: legacy,
            ..node()
        }
        .into(),
    );
    assert_eq!(
        c.review(input, keys).unwrap_err(),
        RegistrationSummaryError::OperatorEncodingConflict
    );
}

use super::{record, row, script};
use crate::{
    chain::{Mine, held_collateral, wallet_masternodes},
    convert::Collateral,
    protx::{
        PlanError, PlanState, PreparedPlan, RegistrarUpdate, SigningError, SigningKey, Target,
        protected_outpoints,
    },
};
use dashcore::{
    Address, Network, OutPoint, PubkeyHash, PublicKey, Transaction, TxIn, TxOut, Txid,
    bls_sig_utils::{BLSPublicKey, BLSSignature, BlsScheme, BlsSkBytes},
    consensus::{deserialize, serialize},
    crypto::ecdsa::EcdsaSecretKey,
    transaction::{
        TransactionPayload as Payload,
        special_transaction::{
            SpecialTransactionBasePayloadEncodable,
            provider_registration::{ProviderMasternodeType, ProviderRegistrationPayload},
            provider_update_revocation::ProviderUpdateRevocationPayload,
            provider_update_service::ProviderUpdateServicePayload,
        },
    },
};
use evolite_api::MasternodeStatus as Status;
use platform_wallet::masternode::MasternodeListSummary;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use zeroize::Zeroizing;

const NET: Network = Network::Testnet;

fn operator() -> BLSPublicKey {
    let public = BlsSkBytes::from_bytes([9; 32])
        .as_scheme(BlsScheme::Modern)
        .public_key()
        .unwrap();
    BLSPublicKey::from_bytes(public.to_bytes())
}

fn key(tag: u8) -> EcdsaSecretKey {
    EcdsaSecretKey::from_bytes(&[tag; 32]).unwrap()
}

fn authority(tag: u8) -> SigningKey {
    SigningKey::Owner(Zeroizing::new(key(tag)))
}

fn owner() -> PubkeyHash {
    PublicKey::new(key(5).public_key()).pubkey_hash()
}

fn point(slot: u32) -> OutPoint {
    OutPoint::new(Txid::from_byte_array([19; 32]), slot)
}

fn fee(slot: u32) -> Transaction {
    Transaction {
        version: 3,
        lock_time: 0,
        input: vec![TxIn {
            previous_output: point(slot),
            ..Default::default()
        }],
        output: vec![TxOut {
            value: 8_000,
            script_pubkey: script(44),
        }],
        special_transaction_payload: None,
    }
}

fn registration() -> Transaction {
    let mut tx = fee(0);
    tx.special_transaction_payload = Some(Payload::ProviderRegistrationPayloadType(
        ProviderRegistrationPayload::new(
            ProviderMasternodeType::Regular,
            0,
            point(1),
            "192.0.2.1:19999".parse().unwrap(),
            owner(),
            operator(),
            PubkeyHash::from_byte_array([3; 20]),
            0,
            script(11),
            tx.hash_inputs(),
            vec![],
            None,
            None,
            None,
        ),
    ));
    tx
}

struct Case {
    reg: Transaction,
    coins: BTreeMap<OutPoint, TxOut>,
    held: BTreeSet<OutPoint>,
}

impl Case {
    fn new() -> Self {
        Self {
            reg: registration(),
            coins: (1..=5)
                .map(|i| {
                    (
                        point(i),
                        TxOut {
                            value: 10_000,
                            script_pubkey: script(45),
                        },
                    )
                })
                .collect(),
            held: protected_outpoints(&BTreeSet::from([point(1)]), &BTreeSet::from([point(2)])),
        }
    }

    fn state(&self) -> PlanState<'_> {
        let node = self.reg.txid();
        PlanState {
            network: NET,
            wallet_id: [9; 32],
            available: &self.coins,
            protected: &self.held,
            target: Some(Target::Registrar {
                node,
                owner: owner().to_byte_array(),
                last_registrar: node,
            }),
        }
    }

    fn build(
        &self,
        slot: u32,
        payee: u8,
        list: &[MasternodeListSummary],
        latest: &Transaction,
    ) -> Result<Transaction, PlanError> {
        RegistrarUpdate {
            operator: operator(),
            voting: PubkeyHash::from_byte_array([8; 20]),
            payout: Address::from_script(&script(payee), NET).unwrap(),
        }
        .unsigned(fee(slot), &self.state(), list, &self.reg, latest)
    }

    fn unsigned(&self, slot: u32, payee: u8) -> Transaction {
        self.build(slot, payee, &[row(self.reg.txid(), true)], &self.reg)
            .unwrap()
    }

    fn preview(&self) -> PreparedPlan {
        PreparedPlan::prepare(&self.unsigned(3, 12), &self.state()).unwrap()
    }

    fn signed(&self) -> Transaction {
        self.preview()
            .sign_update(self.unsigned(3, 12), &self.state(), authority(5))
            .unwrap()
    }
}

fn operator_updates(node: Txid) -> [Transaction; 2] {
    let mut service = fee(5);
    service.special_transaction_payload = Some(Payload::ProviderUpdateServicePayloadType(
        ProviderUpdateServicePayload::new(
            Some(0),
            node,
            "192.0.2.7:19999".parse().unwrap(),
            script(27),
            service.hash_inputs(),
            None,
            None,
            None,
            BLSSignature::from([0; 96]),
        ),
    ));
    let mut revoke = fee(4);
    revoke.special_transaction_payload = Some(Payload::ProviderUpdateRevocationPayloadType(
        ProviderUpdateRevocationPayload::new(
            node,
            1,
            revoke.hash_inputs(),
            BLSSignature::from([0; 96]),
        ),
    ));
    [service, revoke]
}

#[test]
fn only_the_owner_can_authorize_the_reviewed_reward() {
    let case = Case::new();
    let state = case.state();
    assert_eq!(case.preview().fee(), 2_000);
    assert!(
        matches!(
            case.preview()
                .sign_update(case.unsigned(3, 12), &state, authority(6)),
            Err(SigningError::WrongKey)
        ),
        "foreign authority must be rejected before signing"
    );
    for rebuilt in [case.unsigned(3, 13), case.unsigned(4, 12)] {
        assert!(matches!(
            case.preview().sign_update(rebuilt, &state, authority(5)),
            Err(SigningError::Plan(PlanError::Changed))
        ));
    }
    let signed = case.signed();
    let tx: Transaction = deserialize(&serialize(&signed)).expect("signed registrar encoding");
    assert!(tx.input.len() == 1 && tx.input[0].previous_output == point(3));
    assert!(tx.output == fee(3).output);
    let Some(Payload::ProviderUpdateRegistrarPayloadType(p)) = &tx.special_transaction_payload
    else {
        panic!("missing registrar update");
    };
    assert!(
        p.pro_tx_hash == case.reg.txid() && p.script_payout == script(12) && p.payouts.is_none()
    );
    assert!(p.voting_key_hash.to_byte_array() == [8; 20] && p.operator_public_key == operator());
    assert_eq!(p.payload_sig.len(), 65);
    let digest = p.base_payload_hash().to_byte_array();
    assert!(
        dashcore::signer::verify_hash_signature(&digest, &p.payload_sig, &owner().to_byte_array())
            .is_ok()
    );
}

#[test]
fn newer_proof_or_ambiguous_list_blocks_old_preview() {
    let case = Case::new();
    let node = case.reg.txid();
    for list in [
        vec![],
        vec![row(fee(1).txid(), true)],
        vec![row(node, true), row(node, false)],
    ] {
        assert!(matches!(
            case.build(3, 12, &list, &case.reg),
            Err(PlanError::NotInVerifiedList)
        ));
    }
    let list = [row(node, true)];
    let latest = case.signed();
    assert!(matches!(
        case.build(4, 13, &list, &latest),
        Err(PlanError::Changed)
    ));
    let mut current = case.state();
    current.target = Some(Target::Registrar {
        node,
        owner: owner().to_byte_array(),
        last_registrar: latest.txid(),
    });
    assert!(matches!(
        case.preview()
            .sign_update(case.unsigned(3, 12), &current, authority(5)),
        Err(SigningError::Plan(PlanError::Changed))
    ));
    let mut partial = latest;
    if let Some(Payload::ProviderUpdateRegistrarPayloadType(p)) =
        &mut partial.special_transaction_payload
    {
        p.script_payout = Default::default();
    }
    assert!(matches!(
        case.build(3, 12, &list, &partial),
        Err(PlanError::InvalidPayload)
    ));
}

#[test]
fn operator_payloads_cannot_replace_the_owner_plan() {
    let case = Case::new();
    for tx in operator_updates(case.reg.txid()) {
        for target in [
            case.state().target,
            Some(Target::Registration {
                collateral: point(1),
            }),
        ] {
            let state = PlanState {
                target,
                ..case.state()
            };
            assert!(matches!(
                PreparedPlan::prepare(&tx, &state),
                Err(PlanError::InvalidPayload)
            ));
        }
        assert!(matches!(
            case.preview().sign_update(tx, &case.state(), authority(5)),
            Err(SigningError::Plan(PlanError::InvalidPayload))
        ));
    }
}

#[test]
fn new_reservation_cannot_become_an_update_fee() {
    let case = Case::new();
    for slot in [1, 2] {
        assert!(matches!(
            PreparedPlan::prepare(&case.unsigned(slot, 12), &case.state()),
            Err(PlanError::ProtectedInput)
        ));
    }
    let held = protected_outpoints(&case.held, &BTreeSet::from([point(3)]));
    let state = PlanState {
        protected: &held,
        ..case.state()
    };
    assert!(matches!(
        case.preview()
            .sign_update(case.unsigned(3, 12), &state, authority(5)),
        Err(SigningError::Plan(PlanError::ProtectedInput))
    ));
}

#[test]
fn revocation_and_service_history_do_not_release_the_deposit() {
    let case = Case::new();
    let node = case.reg.txid();
    let [service, revoke] = operator_updates(node);
    let update = case.signed();
    let registration = record(&case.reg, 100, 1);
    let updates = [
        record(&revoke, 103, 1),
        record(&service, 102, 1),
        record(&update, 101, 2),
    ];
    let mine = Mine {
        voting: &HashSet::new(),
        scripts: &HashSet::from([script(12).into_bytes()]),
    };
    let active = [row(node, true)];
    let banned = [row(node, false)];
    let listed = Some((banned.as_slice(), Some(103)));
    let project =
        |live: &[_], stored: &[_], list| wallet_masternodes(live, stored, list, &mine, NET);
    let initial = [registration.clone()];
    let before = project(&updates[1..], &initial, listed);
    assert!(before.len() == 1 && before[0].status == Status::PoseBanned);
    let mut stored = updates.to_vec();
    stored.push(registration);
    let mut payment = fee(6);
    payment.version = 2;
    payment.input[0].previous_output = OutPoint::null();
    payment.output = [(11, 900), (12, 73), (27, 600)]
        .map(|(tag, value)| TxOut {
            value,
            script_pubkey: script(tag),
        })
        .to_vec();
    stored.push(record(&payment, 103, 0));
    let payee = Address::from_script(&script(12), NET).unwrap().to_string();
    for (list, status) in [
        (None, Status::Unknown),
        (Some((active.as_slice(), Some(103))), Status::Active),
        (listed, Status::Revoked),
        (Some((&[][..], Some(99))), Status::Pending),
        (Some((&[][..], None)), Status::Pending),
        (Some((&[][..], Some(104))), Status::Retired),
    ] {
        let nodes = project(&updates, &stored, list);
        assert_eq!(nodes.len(), 1);
        assert!(nodes == project(&[], &stored, list));
        assert!(nodes[0].status == status);
        assert!(nodes[0].service.as_deref() == Some("192.0.2.7:19999"));
        assert!(nodes[0].payout.as_deref() == Some(payee.as_str()));
        assert_eq!(
            nodes[0].last_reward,
            evolite_api::LastReward::Known {
                at: 1_790_000_103,
                amount: 73
            }
        );
        let selected = evolite_api::masternode_update::selected(
            evolite_api::Network::Testnet,
            &nodes,
            &node.to_string(),
        );
        assert_eq!(
            selected.is_some(),
            matches!(status, Status::Active | Status::Revoked)
        );
        let held = held_collateral(&nodes);
        if status == Status::Retired {
            assert!(held.is_empty());
            continue;
        }
        assert!(held == BTreeSet::from([point(1)]));
        let guard = Collateral::new(held);
        assert!(guard.guards_outpoint(&point(1), 1));
        assert!(!guard.guards_outpoint(&point(2), 1));
        let explicit = guard.allowing([point(1)]);
        assert!(!explicit.guards_outpoint(&point(1), 1));
        let reserved = explicit.with_reserve(Some(BTreeSet::from([point(1)])));
        assert!(reserved.guards_outpoint(&point(1), 1));
    }
}

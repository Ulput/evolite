use key_wallet::dashcore::blockdata::transaction::special_transaction::TransactionPayload;

use key_wallet::dashcore::{
    PubkeyHash, Transaction,
    consensus::{deserialize, serialize},
};
use serde::Deserialize;

// Public RPC results from dashd v24.0.0-rc.3, regtest. Only transactions, digests and
// owner key IDs from dw-protx's three golden files are needed, never the wallet keys.
// https://github.com/PastaPastaPasta/dashwallet-desktop/tree/2b27351210a93ace270c249cfca65033dbee1ba9/testdata
#[derive(Deserialize)]
struct Vector {
    name: String,
    tx: String,
    digest: Option<String>,
    count: u8,
    valid: Option<bool>,
    #[serde(default)]
    owners: Vec<String>,
}

fn bytes(hex: &str) -> Vec<u8> {
    assert!(hex.len().is_multiple_of(2));
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect()
}

#[test]
fn shared_hashes_match_dashd_rpc() {
    let cases: Vec<Vector> =
        serde_json::from_str(include_str!("testdata/shared_dashd.json")).unwrap();
    for case in cases {
        let wire = bytes(&case.tx);
        let tx: Transaction = deserialize(&wire).unwrap_or_else(|e| panic!("{}: {e}", case.name));
        assert_eq!(serialize(&tx), wire, "wire: {}", case.name);
        let (hash, sigs) = match tx.special_transaction_payload.as_ref().unwrap() {
            TransactionPayload::ProviderRegistrationPayloadType(p) => (
                crate::shared_consent::consent_hash(&tx, p).unwrap(),
                &p.shared_collateral.as_ref().unwrap().join_sigs,
            ),
            TransactionPayload::ProviderDissolvePayloadType(p) => (
                crate::shared_dissolve::dissolve_sighash(&tx, p, case.count),
                &p.signatures,
            ),
            _ => panic!("{}: unexpected payload", case.name),
        };
        if let Some(expected) = case.digest {
            assert_eq!(hash.to_string(), expected, "digest: {}", case.name);
        }
        if let Some(expected) = case.valid {
            assert_eq!(sigs.len(), case.owners.len(), "{}", case.name);
            let valid = sigs.iter().zip(case.owners).all(|(sig, id)| {
                let owner = PubkeyHash::from_byte_array(bytes(&id).try_into().unwrap());
                crate::shared_consent::signed_by(hash, sig, owner)
            });
            assert_eq!(valid, expected, "signatures: {}", case.name);
        }
    }
}

#[test]
fn shared_refund_outputs_match_dashd_admission() {
    use crate::shared_dissolve::{RegisteredShares, check_refund_outputs};
    use key_wallet::dashcore::blockdata::transaction::special_transaction::provider_registration::CollateralShare;
    use key_wallet::dashcore::{OutPoint, ScriptBuf};
    use std::collections::BTreeMap;

    #[derive(Deserialize)]
    struct Node {
        registered: u32,
        period: u32,
        penalty: u64,
        shares: Vec<(i64, String, String, String)>,
    }
    #[derive(Deserialize)]
    struct Case {
        name: String,
        collateral: OutPoint,
        tip: u32,
        refusal: Option<String>,
    }
    #[derive(Deserialize)]
    struct Data {
        nodes: BTreeMap<OutPoint, Node>,
        cases: Vec<Case>,
    }
    let data: Data = serde_json::from_str(include_str!("testdata/shared_refunds.json")).unwrap();
    let wire: Vec<Vector> =
        serde_json::from_str(include_str!("testdata/shared_dashd.json")).unwrap();
    assert_eq!(data.cases.len(), 9);
    for case in data.cases {
        let v = wire.iter().find(|v| v.name == case.name).unwrap();
        let tx: Transaction = deserialize(&bytes(&v.tx)).unwrap();
        let saved = &data.nodes[&case.collateral];
        let shares: Vec<_> = saved
            .shares
            .iter()
            .map(|(amount, refund, reward, owner)| CollateralShare {
                amount: *amount,
                script_refund: ScriptBuf::from_bytes(bytes(refund)),
                script_reward: ScriptBuf::from_bytes(bytes(reward)),
                owner_key_hash: PubkeyHash::from_byte_array(bytes(owner).try_into().unwrap()),
            })
            .collect();
        let node = RegisteredShares {
            collateral: case.collateral,
            registered_height: saved.registered,
            early_period_blocks: saved.period,
            early_penalty: saved.penalty,
            shares: &shares,
        };
        assert_eq!(
            check_refund_outputs(&tx, &node, case.tip + 1).err(),
            case.refusal.as_deref(),
            "{}",
            case.name
        );
        if case.name == "standby_no_penalty_early" {
            let end = saved.registered + saved.period;
            assert_eq!(
                check_refund_outputs(&tx, &node, end - 1),
                Err("bad-prodis-penalty-floor")
            );
            assert_eq!(check_refund_outputs(&tx, &node, end), Ok(()));
        }
        if case.name == "last_actor_dust" {
            let mut adjusted = tx.clone();
            let limit = adjusted
                .output
                .last()
                .unwrap()
                .script_pubkey
                .dust_value()
                .to_sat();
            assert_eq!(limit, 546);
            for (value, expected) in [(limit - 1, Err("dust")), (limit, Ok(()))] {
                adjusted.output.last_mut().unwrap().value = value;
                assert_eq!(
                    check_refund_outputs(&adjusted, &node, case.tip + 1),
                    expected
                );
            }
        }
    }
}

#[test]
fn shared_exit_uses_the_reviewed_funding_and_real_owner_key() {
    use crate::shared_exit::Exit;
    use key_wallet::account::AccountType;
    use key_wallet::bip32::ChildNumber;
    use key_wallet::dashcore::{Network, PublicKey};
    let cases: Vec<Vector> =
        serde_json::from_str(include_str!("testdata/shared_dashd.json")).unwrap();
    let tx = |name: &str| -> Transaction {
        let v = cases.iter().find(|c| c.name == name).unwrap();
        deserialize(&bytes(&v.tx)).unwrap()
    };
    let mut reg = tx("three_shares_early");
    let expected = tx("standby_penalty_early");
    let actor = 1;
    let path = AccountType::ProviderOwnerKeys
        .derivation_path(Network::Testnet)
        .unwrap()
        .child(ChildNumber::from_normal_idx(7).unwrap());
    let exit = Exit::build(&reg, 604, 608, actor, 100_000, path.clone()).unwrap();
    let Some(TransactionPayload::ProviderDissolvePayloadType(p)) =
        expected.special_transaction_payload.as_ref()
    else {
        panic!()
    };
    assert_eq!(
        exit.review.digest,
        crate::shared_dissolve::dissolve_sighash(&expected, p, 1).to_string()
    );
    let keys = key_wallet::Wallet::from_seed_bytes(
        [37u8; 64],
        Network::Testnet,
        key_wallet::wallet::initialization::WalletAccountCreationOptions::Default,
    )
    .unwrap();
    let approved = exit.review.clone();
    assert!(
        exit.sign(&keys, &approved).is_err(),
        "refund or reward address alone cannot sign"
    );
    let public = keys.derive_public_key(&path).unwrap();
    let owner = PublicKey::new(public).pubkey_hash();
    let Some(TransactionPayload::ProviderRegistrationPayloadType(p)) =
        reg.special_transaction_payload.as_mut()
    else {
        panic!()
    };
    p.shared_collateral.as_mut().unwrap().shares[usize::from(actor)].owner_key_hash = owner;
    let make = || Exit::build(&reg, 604, 608, actor, 100_000, path.clone()).unwrap();
    let requested = make();
    let correct = requested.review.clone();
    let mut changed = correct.clone();
    changed.refund -= 1;
    assert!(requested.sign(&keys, &changed).is_err());
    let file = make().sign(&keys, &correct).unwrap();
    let signed: Transaction = deserialize(&file.0).unwrap();
    let Some(TransactionPayload::ProviderDissolvePayloadType(p)) =
        signed.special_transaction_payload.as_ref()
    else {
        panic!()
    };
    let hash = crate::shared_dissolve::dissolve_sighash(&signed, p, 1);
    assert_eq!(p.signatures.len(), 1);
    assert!(crate::shared_consent::signed_by(
        hash,
        &p.signatures[0],
        owner
    ));
    assert_eq!(hash.to_string(), correct.digest);
    assert_eq!(signed.output, expected.output);
}

#[test]
fn standby_pair_signs_full_and_immediate_variants() {
    use crate::shared_dissolve::check_prodis;
    use crate::shared_exit::Exit;
    use key_wallet::account::AccountType;
    use key_wallet::bip32::ChildNumber;
    use key_wallet::dashcore::{Network, PublicKey};
    let cases: Vec<Vector> =
        serde_json::from_str(include_str!("testdata/shared_dashd.json")).unwrap();
    let v = cases
        .iter()
        .find(|c| c.name == "three_shares_early")
        .unwrap();
    let mut reg: Transaction = deserialize(&bytes(&v.tx)).unwrap();
    let actor = 1u16;
    let path = AccountType::ProviderOwnerKeys
        .derivation_path(Network::Testnet)
        .unwrap()
        .child(ChildNumber::from_normal_idx(7).unwrap());
    let keys = key_wallet::Wallet::from_seed_bytes(
        [37u8; 64],
        Network::Testnet,
        key_wallet::wallet::initialization::WalletAccountCreationOptions::Default,
    )
    .unwrap();
    let public = keys.derive_public_key(&path).unwrap();
    let owner = PublicKey::new(public).pubkey_hash();
    let (early_penalty, early_period, shares) = {
        let Some(TransactionPayload::ProviderRegistrationPayloadType(p)) =
            reg.special_transaction_payload.as_mut()
        else {
            panic!()
        };
        let terms = p.shared_collateral.as_mut().unwrap();
        terms.shares[usize::from(actor)].owner_key_hash = owner;
        (
            terms.early_penalty,
            terms.early_period_blocks,
            terms.shares.clone(),
        )
    };
    let signed = Exit::standby_pair(&reg, 604, actor, 100_000, path)
        .unwrap()
        .sign(&keys)
        .unwrap();
    assert_eq!(signed.full_review.penalty, 0);
    assert!(signed.full_review.early_until == Some(604 + early_period));
    let immediate = signed
        .immediate
        .expect("early penalty yields immediate variant");
    assert_eq!(immediate.0.penalty, early_penalty);
    let parse =
        |file: &evolite_api::SharedExitFile| -> Transaction { deserialize(&file.0).unwrap() };
    let full_tx = parse(&signed.full);
    let immediate_tx = parse(&immediate.1);
    assert_ne!(full_tx.txid(), immediate_tx.txid());
    let node = crate::shared_dissolve::RegisteredShares {
        collateral: full_tx.input[0].previous_output,
        registered_height: 604,
        early_period_blocks: early_period,
        early_penalty: early_penalty as u64,
        shares: &shares,
    };
    assert_eq!(
        check_prodis(&full_tx, &node, 604 + early_period, true),
        Ok(())
    );
    assert_eq!(check_prodis(&immediate_tx, &node, 604, true), Ok(()));
    assert_eq!(
        check_prodis(&full_tx, &node, 605, true),
        Err("bad-prodis-penalty-floor")
    );
}

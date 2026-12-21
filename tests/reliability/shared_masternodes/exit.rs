use super::fixture::{PENALTY, destination, frozen, registration, script};
use crate::shared_dissolve::{DissolveRefusal, RegisteredShares, check_outputs};
use crate::shared_exit::Exit;
use evolite_api::SharedError;
use key_wallet::DerivationPath;
use key_wallet::dashcore::blockdata::transaction::special_transaction::{
    TransactionPayload, provider_dissolve::ProviderDissolvePayload,
};
use key_wallet::dashcore::consensus::serialize;
use key_wallet::dashcore::ecdsa::EcdsaRecSignature;
use key_wallet::dashcore::hashes::sha256d;
use key_wallet::dashcore::{OutPoint, Transaction, TxIn, TxOut};

// Independent expected outputs. The two other shares have weight 2:5.
// The last gets all three remaining duffs. Only the actor pays the fee.
pub(super) fn refund(early: bool) -> Transaction {
    let values = if early {
        [20_002_000_000, 50_005_000_003, 29_992_998_997]
    } else {
        [20_000_000_000, 50_000_000_000, 29_999_999_000]
    };
    let id = registration().txid();
    Transaction {
        version: 3,
        lock_time: 0,
        input: vec![TxIn {
            previous_output: OutPoint::new(id, 1),
            sequence: u32::MAX,
            ..Default::default()
        }],
        output: values
            .into_iter()
            .zip([20, 22, 21])
            .map(|(value, tag)| TxOut {
                value,
                script_pubkey: script(tag),
            })
            .collect(),
        special_transaction_payload: Some(TransactionPayload::ProviderDissolvePayloadType(
            ProviderDissolvePayload {
                version: 1,
                pro_tx_hash: id,
                actor_index: 1,
                // Count only. No signing or signature verification in these checks.
                signatures: vec![EcdsaRecSignature::from([0u8; 65])],
            },
        )),
    }
}

// Bind the private Exit transaction through its review commitment. Encode
// the fixed vector independently of Exit, split_by_shares and dissolve_sighash.
fn expected_digest(tx: &Transaction) -> String {
    let mut bytes = serialize(&String::from("DashSharedMNDissolve"));
    bytes.extend(1u16.to_le_bytes());
    bytes.extend(3i16.to_le_bytes());
    bytes.extend(tx.tx_type().to_u16().to_le_bytes());
    bytes.extend(0u32.to_le_bytes());
    bytes.extend(serialize(&tx.input[0].previous_output));
    bytes.extend(u32::MAX.to_le_bytes());
    for out in &tx.output {
        bytes.extend(serialize(out));
    }
    bytes.extend(serialize(&tx.input[0].previous_output.txid));
    bytes.extend(1u16.to_le_bytes());
    bytes.push(1);
    sha256d::Hash::hash(&bytes).to_string()
}

#[test]
fn exit_review_commits_to_all_refunds_on_both_sides_of_the_boundary() {
    let (tx, _) = frozen().frozen().unwrap();
    let pair = Exit::standby_pair(&tx, 100, 1, 1000, DerivationPath::master()).unwrap();
    let early = pair.immediate.expect("missing early exit").review;
    for (height, expected) in [
        (149, &early),
        (150, &pair.full.review),
        (151, &pair.full.review),
        (149, &early),
    ] {
        let review = Exit::build(&tx, 100, height, 1, 1000, DerivationPath::master())
            .unwrap()
            .review;
        let vector = refund(height < 150);
        assert!(review == *expected);
        assert_eq!(
            (review.share_index, review.share, review.fee),
            (1, 30_000_000_000, 1000)
        );
        assert_eq!(review.early_until, Some(150));
        assert_eq!(review.penalty, if height < 150 { PENALTY } else { 0 });
        assert_eq!(review.refund, vector.output[2].value as i64);
        assert!(review.refund_address == destination(21));
        assert!(review.pro_tx == tx.txid().to_string());
        assert_eq!(
            vector.output.iter().map(|o| o.value).sum::<u64>() + 1000,
            tx.output[1].value
        );
        assert!(
            review.digest == expected_digest(&vector),
            "refund commitment changed"
        );
    }
    assert!(matches!(
        Exit::build(&tx, 100, 99, 1, 1000, DerivationPath::master()),
        Err(SharedError::InvalidHeight)
    ));
    assert!(matches!(
        Exit::build(&tx, 100, 150, 3, 1000, DerivationPath::master()),
        Err(SharedError::UnknownShare)
    ));
    let mut edited = tx;
    edited.output[1].value -= 1;
    assert!(matches!(
        Exit::build(&edited, 100, 150, 1, 1000, DerivationPath::master()),
        Err(SharedError::CollateralMismatch)
    ));
}

#[test]
fn refund_validator_rejects_a_second_actor_payment_and_diversion() {
    let reg = registration();
    let Some(TransactionPayload::ProviderRegistrationPayloadType(p)) =
        &reg.special_transaction_payload
    else {
        unreachable!()
    };
    let node = RegisteredShares {
        collateral: OutPoint::new(reg.txid(), 1),
        registered_height: 100,
        early_period_blocks: 50,
        early_penalty: PENALTY as u64,
        shares: &p.shared_collateral.as_ref().unwrap().shares,
    };
    let check = |tx: &Transaction, height| check_outputs(tx, &node, height, None, false);
    assert_eq!(
        check(&refund(false), 149),
        Err(DissolveRefusal::PenaltyFloor)
    );
    for (early, at) in [(true, 149), (false, 150)] {
        let valid = refund(early);
        assert_eq!(check(&valid, at), Ok(()));
        // Split the actor's output without changing total value, fee or payee.
        let mut duplicate = valid.clone();
        let mut extra = duplicate.output[2].clone();
        extra.value = 10_000;
        duplicate.output[2].value -= extra.value;
        duplicate.output.push(extra);
        assert_eq!(
            check(&duplicate, at),
            Err(DissolveRefusal::PayeeCount),
            "second actor refund accepted"
        );
        let mut redirected = valid.clone();
        redirected.output[0].script_pubkey = script(31);
        assert_eq!(check(&redirected, at), Err(DissolveRefusal::Payee));
        let mut wrong = valid.clone();
        wrong.input[0].previous_output.vout = 0;
        assert_eq!(check(&wrong, at), Err(DissolveRefusal::Input));
        assert_eq!(check(&valid, at), Ok(()));
    }
}

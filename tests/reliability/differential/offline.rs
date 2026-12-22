//! Synthetic wire data only. Expected bytes were calculated separately from
//! the legacy field layout, without calling the product encoders.
use super::*;

const WHEN: i64 = 1_800_000_000;

#[test]
fn payment_projection_binds_bytes_amounts_and_duplicate() {
    let payload = include_bytes!("payment.json").trim_ascii_end();
    let expected = [
        80, 222, 174, 158, 91, 192, 63, 38, 215, 30, 179, 144, 117, 177, 90, 171, 21, 189, 17, 163,
        0, 100, 131, 231, 228, 145, 202, 214, 75, 197, 238, 177,
    ];
    let (
        _,
        Request::Payment {
            spend,
            bad,
            selected,
        },
    ) = serde_json::from_slice::<(String, Request)>(payload).unwrap()
    else {
        panic!("payment fixture")
    };
    assert!(deserialize::<Transaction>(&bad[..bad.len() - 1]).is_err());
    let wrong = (selected.0, selected.1 + 1);
    assert_eq!(payment(&spend, &bad, wrong)[1], json!([false, false]));
    let observed = payment(&spend, &bad, selected);
    assert_eq!(observed[0][2], 1000);
    assert_eq!(observed[1][0], true, "selection guard refused original");
    assert_eq!(observed[1][1], false, "selection guard accepted duplicate");
    assert_eq!(project(payload), expected);
}

#[test]
fn collateral_commits_to_creation_time_and_wire_order() {
    // A minimal payload isolates the object codec from proposal field validation.
    let mut item = object(br#"{"type":1}"#.to_vec(), WHEN, [0; 32]);
    let expected = [
        224, 6, 223, 44, 248, 177, 223, 132, 80, 240, 156, 166, 140, 190, 195, 64, 54, 72, 57, 135,
        171, 32, 235, 71, 1, 35, 211, 55, 112, 175, 243, 35,
    ];
    assert_eq!(item.hash(), expected);
    item.collateral_hash[0] = 1;
    assert_eq!(item.hash(), expected);
    let script = key_wallet::dashcore::ScriptBuf::new_op_return(&item.hash());
    assert_eq!(script.as_bytes()[..2], [0x6a, 32]);
    assert_eq!(&script.as_bytes()[2..], &expected);
    item.time += 1;
    assert_ne!(item.hash(), expected);
    let rules = params(Network::Regtest).unwrap();
    assert_eq!(
        (rules.proposal_fee, rules.fee_confirmations),
        (100_000_000, 6)
    );
}

#[test]
fn funding_vote_distinguishes_wire_order_and_rejects_bad_outcome() {
    // A non-signature placeholder exercises decoding only.
    let mut bytes: Vec<u8> = (0..32).collect();
    bytes.extend(2_u32.to_le_bytes());
    bytes.extend([9; 32]);
    bytes.extend(2_i32.to_le_bytes());
    bytes.extend(1_i32.to_le_bytes());
    bytes.extend(WHEN.to_le_bytes());
    bytes.push(65);
    bytes.extend([0; 65]);
    let v = GovernanceVote::decode(&bytes).unwrap();
    assert_eq!(v.outcome, VoteOutcome::No);
    assert_eq!(v.signal, VoteSignal::Funding);
    assert_eq!(
        v.vote_hash(),
        [
            100, 37, 25, 102, 133, 229, 141, 2, 54, 116, 16, 101, 191, 189, 41, 177, 124, 87, 182,
            35, 202, 159, 132, 106, 121, 132, 191, 201, 99, 235, 242, 21,
        ]
    );
    assert!(!v.verify_voting_key(Network::Regtest, &[0; 20]));
    bytes[68] = 4;
    assert_eq!(
        GovernanceVote::decode(&bytes),
        Err(evolite_gov::Error::InvalidVote)
    );
}

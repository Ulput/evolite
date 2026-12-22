//! Differential product probe. Only the isolated supervisor can compare its
//! private output with fresh observations from the independent node.
mod offline;

use crate::governance::proposal_fee::SignedFee;
use evolite_api::{ProposalChange, ProposalCoin, ProposalOutpoint};
use evolite_gov::{
    GovernanceObject, GovernanceVote, Network, ObjectKind, Tally, TallyInput, VoteOutcome,
    VoteSignal, params, validate_proposal,
};
use key_wallet::dashcore::{
    OutPoint, Transaction, Txid,
    consensus::{deserialize, serialize},
};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};

#[derive(Deserialize)]
struct Spend {
    raw: Vec<u8>,
    value: u64,
    source: String,
    change: String,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
enum Request {
    Payment {
        #[serde(flatten)]
        spend: Spend,
        bad: Vec<u8>,
        selected: ([u8; 32], u32),
    },
    Proposal {
        #[serde(flatten)]
        spend: Spend,
        data: Vec<u8>,
        when: i64,
    },
    Vote {
        raw: Vec<u8>,
        bad: Vec<u8>,
        key_id: [u8; 20],
        now: i64,
        evo: bool,
    },
}

fn decode(raw: &[u8]) -> Transaction {
    let tx: Transaction = deserialize(raw).expect("transaction decode");
    assert!(serialize(&tx) == raw && tx.special_transaction_payload.is_none());
    tx
}

fn transaction(tx: &Transaction, value: u64, depth: u32) -> (Value, u64) {
    assert!(tx.input.len() == 1 && tx.output.len() == 2);
    let input = &tx.input[0];
    let point = input.previous_output;
    let mut fee = value;
    let outputs = tx
        .output
        .iter()
        .map(|o| {
            fee = fee.checked_sub(o.value).expect("output exceeds input");
            json!([o.value, o.script_pubkey.as_bytes()])
        })
        .collect::<Vec<_>>();
    let decoded = json!([
        tx.txid().to_string(),
        tx.version,
        tx.lock_time,
        point.txid.to_string(),
        point.vout,
        input.sequence,
        outputs
    ]);
    (json!([decoded, value, fee, depth]), fee)
}

fn payment(spend: &Spend, bad: &[u8], selected: ([u8; 32], u32)) -> Value {
    let tx = decode(&spend.raw);
    let other = decode(bad);
    // Validate the mutation separately from the wallet's decision.
    let (observed, _) = transaction(&tx, spend.value, 1);
    let mut duplicate = tx.clone();
    duplicate.input.push(tx.input[0].clone());
    assert!(duplicate == other);

    // The supervisor chooses the coin before either transaction exists.
    // This is the production selection guard, not full wallet admission.
    let chosen = [format!(
        "{}:{}",
        Txid::from_byte_array(selected.0),
        selected.1
    )];
    let kept = |candidate: &Transaction| {
        crate::coins::inputs_kept(
            candidate.input.iter().map(|input| &input.previous_output),
            &chosen,
            true,
        )
    };
    json!([observed, [kept(&tx), kept(&other)]])
}

fn object(data: Vec<u8>, when: i64, collateral_hash: [u8; 32]) -> GovernanceObject {
    GovernanceObject {
        parent_hash: [0; 32],
        revision: 1,
        time: when,
        collateral_hash,
        data,
        kind: ObjectKind::Proposal,
        outpoint: OutPoint::null(),
        signature: Vec::new(),
    }
}

fn proposal(spend: Spend, data: Vec<u8>, when: i64) -> Value {
    let rules = params(Network::Regtest).unwrap();
    let tx = decode(&spend.raw);
    let (observed, fee) = transaction(&tx, spend.value, rules.fee_confirmations);
    let point = tx.input[0].previous_output;
    let coins = [ProposalCoin {
        outpoint: ProposalOutpoint {
            txid: point.txid.to_string(),
            vout: point.vout,
        },
        amount: spend.value.try_into().unwrap(),
        address: spend.source,
        confirmations: None,
    }];
    let change = ProposalChange {
        amount: tx.output[1].value.try_into().unwrap(),
        address: spend.change,
    };
    let id = tx.txid().to_byte_array();
    let mut item = object(data, when, id);
    let checked = validate_proposal(&item.data, Network::Regtest, when, true, false).unwrap();
    assert!(GovernanceObject::decode(&item.encode().unwrap()).unwrap() == item);
    let hash = item.hash();
    let binds = |commitment| {
        SignedFee::restore(&spend.raw, id, commitment, &coins, Some(&change), fee)
            .is_ok_and(|signed| signed.bytes() == spend.raw)
    };
    item.time += 1;
    json!([
        observed,
        hash,
        rules.proposal_fee,
        checked.payment_amount,
        binds(hash),
        binds(item.hash())
    ])
}

fn vote(raw: &[u8], bad: &[u8], key_id: &[u8; 20], now: i64, evo: bool) -> Value {
    let yes = GovernanceVote::decode(raw).unwrap();
    let no = GovernanceVote::decode(bad).unwrap();
    assert!(yes.encode().unwrap() == raw && no.encode().unwrap() == bad);
    assert!(yes.signal == VoteSignal::Funding && yes.outcome == VoteOutcome::Yes);
    let mut changed = yes.clone();
    changed.outcome = VoteOutcome::No;
    assert!(changed == no);
    let valid =
        |v: &GovernanceVote| v.valid_at(now) && v.verify_voting_key(Network::Regtest, key_id);
    let tally = Tally::count(
        [&no, &yes]
            .into_iter()
            .filter(|v| valid(v))
            .map(|v| TallyInput {
                outcome: v.outcome,
                is_evonode: evo,
            }),
        evolite_gov::voting_weight(evo),
        params(Network::Regtest).unwrap().min_quorum,
    )
    .unwrap();
    json!([
        yes.vote_hash(),
        valid(&yes),
        valid(&no),
        [tally.yes, tally.no, tally.abstain, tally.absolute_yes]
    ])
}

fn project(payload: &[u8]) -> [u8; 32] {
    let (_, request): (String, Request) = serde_json::from_slice(payload).expect("private request");
    let result = match request {
        Request::Payment {
            spend,
            bad,
            selected,
        } => payment(&spend, &bad, selected),
        Request::Proposal { spend, data, when } => proposal(spend, data, when),
        Request::Vote {
            raw,
            bad,
            key_id,
            now,
            evo,
        } => vote(&raw, &bad, &key_id, now, evo),
    };
    Sha256::new()
        .chain_update(payload)
        .chain_update(b"\n")
        .chain_update(serde_json::to_vec(&result).unwrap())
        .finalize()
        .into()
}

#[test]
#[ignore = "requires a private single-use input pipe from the isolated supervisor"]
fn product_probe() {
    let mut payload = Vec::new();
    std::io::stdin()
        .take(16385)
        .read_to_end(&mut payload)
        .unwrap();
    assert!(!payload.is_empty() && payload.len() <= 16384);
    let digest = project(&payload);
    writeln!(std::io::stdout().lock(), "\nprojection={}", json!(digest)).unwrap();
}

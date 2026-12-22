//! Parent-side audit. Count everything the receivers saw, then compare the
//! bytes to the review, the two client stores and the synthetic funding block.
use super::*;
use crate::reliability::storage;
use crate::reliability::transport::{Counts, Effect, Receiver};
use dashcore::{OutPoint, ScriptBuf};
use evolite_gov::GovernanceObject;
use rusqlite::Connection;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::io;

fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

// Classification must not reject a second transaction just because its
// inputs or amount differ from the approved transaction. Audit that later.
pub(super) fn payment(raw: &[u8]) -> io::Result<Effect> {
    let tx: Transaction = deserialize(raw).map_err(|_| invalid())?;
    if serialize(&tx) != raw
        || tx.input.is_empty()
        || tx.output.is_empty()
        || tx.special_transaction_payload.is_some()
        || tx
            .input
            .iter()
            .any(|i| i.previous_output.is_null() || i.script_sig.is_empty())
        || tx
            .output
            .iter()
            .any(|o| !o.script_pubkey.is_p2pkh() && !o.script_pubkey.is_op_return())
    {
        return Err(invalid());
    }
    Ok(Effect::Payment {
        inputs: tx
            .input
            .iter()
            .map(|i| serialize(&i.previous_output))
            .collect(),
    })
}

pub(super) fn object(raw: &[u8]) -> io::Result<Effect> {
    let item = GovernanceObject::decode(raw).map_err(|_| invalid())?;
    if !item.is_proposal() || item.encode().map_err(|_| invalid())? != raw {
        return Err(invalid());
    }
    Ok(Effect::NoPayment)
}

fn commitment(item: &GovernanceObject) -> [u8; 32] {
    let mut bytes = vec![0; 32];
    bytes.extend(1_i32.to_le_bytes());
    bytes.extend(CLOCK.to_le_bytes());
    bytes.extend(serialize(&evolite_common::hex(&item.data).into_bytes()));
    bytes.extend(serialize(&OutPoint::null()));
    bytes.push(0);
    bytes.extend(u32::MAX.to_le_bytes());
    bytes.push(0);
    Sha256::digest(Sha256::digest(bytes)).into()
}

fn amounts(tx: &Transaction, hash: [u8; 32], fee: u64, change: u64) -> bool {
    let source = client::funding();
    let mut script = vec![0x6a, 32];
    script.extend(hash);
    let mut inputs = 0_u64;
    for (index, input) in tx.input.iter().enumerate() {
        if index > 1
            || input.previous_output != OutPoint::new(source.txid(), index as u32)
            || input.sequence != u32::MAX
            || input.script_sig.is_empty()
            || !input.witness.is_empty()
        {
            return false;
        }
        inputs += source.output[index].value;
    }
    tx.version == 3
        && tx.lock_time == 0
        && tx.special_transaction_payload.is_none()
        && tx.input.len() == 2
        && tx.output.len() == 2
        && tx.output[0].script_pubkey == ScriptBuf::from_bytes(script)
        && tx.output[0].value == 100_000_000
        && tx.output[1].script_pubkey == client::scripts().1
        && tx.output[1].value == change
        && change == CHANGE
        && inputs.checked_sub(tx.output[0].value + change) == Some(fee)
        && fee == NETWORK_FEE
}

fn schedule(item: &GovernanceObject, end: i64) -> bool {
    let Ok(data) = serde_json::from_slice::<Value>(&item.data) else {
        return false;
    };
    let fields = client::draft();
    item.time == CLOCK
        && item.parent_hash == [0; 32]
        && item.revision == 1
        && item.outpoint.is_null()
        && item.signature.is_empty()
        && item.is_proposal()
        && end == END
        && data["end_epoch"] == end
        && data["start_epoch"] == CLOCK + 1729
        && data["name"] == fields.name
        && data["payment_address"] == fields.payment_address
        && data["url"] == fields.url
        && data["payment_amount"].as_f64() == Some(3.0)
        && data["type"] == 1
        && data.as_object().is_some_and(|obj| obj.len() == 7)
}

fn read<T>(root: &Path, file: &str, inspect: impl FnOnce(&Connection) -> T) -> T {
    let mut db = storage::open_existing(&root.join(file)).unwrap();
    let snapshot = db.transaction().unwrap();
    storage::check_integrity(&snapshot).unwrap();
    inspect(&snapshot)
}

pub(super) fn mined(root: &Path) -> bool {
    read(root, WALLET, |db| {
        db.query_row(
            "SELECT EXISTS(SELECT 1 FROM core_transactions WHERE height=?1)",
            [HEIGHT + 1],
            |row| row.get(0),
        )
        .unwrap()
    })
}

fn count(db: &Connection, sql: &str) -> u64 {
    let value: i64 = db.query_row(sql, [], |row| row.get(0)).unwrap();
    u64::try_from(value).expect("non-negative SQLite count or total")
}

pub(super) fn wallet(root: &Path, spent: Option<&Transaction>) {
    read(root, WALLET, |db| {
        assert_eq!(count(db, "SELECT count(*) FROM wallets"), 1);
        let key = |id, vout| {
            bincode::serde::encode_to_vec(OutPoint::new(id, vout), bincode::config::standard())
                .unwrap()
        };
        let source = client::funding();
        let change = client::scripts().1;
        let stored: u32 = db
            .query_row(
                "SELECT count(*) FROM core_address_pool WHERE pool_type=1 AND script=?1",
                [change.as_bytes()],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(stored, 1);
        for (i, coin) in source.output.iter().enumerate() {
            let spent_flag: bool = db
                .query_one(
                    "SELECT spent FROM core_utxos WHERE outpoint=?1 AND script=?2 AND value=?3",
                    rusqlite::params![
                        key(source.txid(), i as u32),
                        coin.script_pubkey.as_bytes(),
                        i64::try_from(coin.value).expect("coin value fits SQLite INTEGER")
                    ],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(spent_flag, spent.is_some() && i < 2);
        }
        let total = count(db, "SELECT sum(value) FROM core_utxos WHERE spent=0");
        if let Some(tx) = spent {
            assert_eq!(total, 140_000_000 + CHANGE);
            let actual: i64 = db
                .query_one(
                    "SELECT value FROM core_utxos WHERE spent=0 AND outpoint=?1 AND script=?2",
                    rusqlite::params![key(tx.txid(), 1), change.as_bytes()],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(u64::try_from(actual).expect("non-negative change"), CHANGE);
        } else {
            assert_eq!(total, 260_000_000);
        }
        let history = count(db, "SELECT count(*) FROM core_transactions");
        assert_eq!(history, 1 + u64::from(spent.is_some()));
    });
}

pub(super) fn empty_journals(root: &Path) {
    for journal in [FEE, OBJECT] {
        read(root, journal, |db| {
            assert_eq!(count(db, "SELECT count(*) FROM events"), 0);
        });
    }
}

// Check the committed prefix even when the child signed and sent in one
// process. Final counts alone would also accept a send before readiness.
fn signing_order(root: &Path, signed: &[u8], sends: u64) {
    // Wire kinds in the external transport journal.
    const ENTERED: u8 = 1;
    const SUBMIT: u8 = 2;
    const COMPLETED: u8 = 5;
    const READY: u8 = 6;

    read(root, FEE, |db| {
        let mut statement = db
            .prepare("SELECT kind, body, accepted, valid FROM events ORDER BY seq")
            .unwrap();
        let mut rows = statement.query([]).unwrap();
        let prefix = [
            (ENTERED, &[][..], false),
            (COMPLETED, &[][..], false),
            (READY, signed, false),
        ];
        let submissions = (0..sends).map(|_| (SUBMIT, signed, true));
        for (kind, body, accepted) in prefix.into_iter().chain(submissions) {
            let row = rows.next().unwrap().expect("missing deposit event");
            assert_eq!(
                row.get::<_, u8>(0).unwrap(),
                kind,
                "deposit event out of order"
            );
            assert!(row.get::<_, Vec<u8>>(1).unwrap() == body);
            assert_eq!(row.get::<_, bool>(2).unwrap(), accepted);
            assert!(row.get::<_, bool>(3).unwrap());
        }
        assert!(rows.next().unwrap().is_none(), "unexpected deposit event");
    });
}

pub(super) fn unsigned(root: &Path) {
    wallet(root, None);
    read(root, JOURNAL, |db| {
        assert_eq!(count(db, "SELECT count(*) FROM own_proposals"), 0)
    });
}

pub(super) struct Record {
    pub(super) fee: Vec<u8>,
    pub(super) object: Vec<u8>,
    pub(super) facts: Value,
}

pub(super) fn record(root: &Path) -> Record {
    read(root, JOURNAL, |db| {
        let (fee, object, plan, facts, end, hash, collateral) = db
            .query_one(
                "SELECT fee_tx,object_raw,plan,facts,end_epoch,hash,fee_txid FROM own_proposals",
                [],
                |r| {
                    Ok((
                        r.get::<_, Vec<u8>>(0)?,
                        r.get::<_, Vec<u8>>(1)?,
                        r.get::<_, Vec<u8>>(2)?,
                        r.get::<_, Vec<u8>>(3)?,
                        r.get::<_, i64>(4)?,
                        r.get::<_, [u8; 32]>(5)?,
                        r.get::<_, [u8; 32]>(6)?,
                    ))
                },
            )
            .unwrap();
        let tx: Transaction = deserialize(&fee).unwrap();
        let item = GovernanceObject::decode(&object).unwrap();
        let plan: Value = serde_json::from_slice(&plan).unwrap();
        let facts: Value = serde_json::from_slice(&facts).unwrap();
        assert!(schedule(&item, end) && hash == commitment(&item));
        assert!(item.collateral_hash == collateral && collateral == tx.txid().to_byte_array());
        assert!(plan["start_epoch"] == CLOCK + 1729 && plan["preview_tip_height"] == HEIGHT);
        assert!(plan["transport"] == 2 && plan["draft"]["payment_count"] == 2);
        assert!(plan["draft"]["first_superblock_height"] == 4224);
        let fee_due = plan["network_fee"].as_u64().unwrap();
        let change = plan["change_amount"].as_u64().unwrap();
        assert!(amounts(&tx, hash, fee_due, change));
        let address =
            dashcore::Address::from_script(&client::scripts().1, Network::Testnet).unwrap();
        assert!(plan["change_address"] == address.to_string());
        assert!(plan["inputs"].as_array().unwrap().len() == 2);
        for (i, input) in tx.input.iter().enumerate() {
            let stored = &plan["inputs"][i];
            assert!(
                stored[0] == input.previous_output.txid.to_string()
                    && stored[1] == input.previous_output.vout
                    && stored[2] == 60_000_000
            );
        }
        Record { fee, object, facts }
    })
}

pub(super) fn check(
    root: &Path,
    fee: &Receiver,
    gov: &Receiver,
    sends: u64,
    objects: u64,
    rpc: bool,
    spent: bool,
) -> Record {
    let saved = record(root);
    let tx: Transaction = deserialize(&saved.fee).unwrap();
    wallet(root, spent.then_some(&tx));
    assert_eq!(
        fee.counts().unwrap(),
        Counts {
            signer_entered: 1,
            signer_completed: 1,
            signed_object_ready: 1,
            ready_objects: 1,
            transmissions: sends,
            acceptances: sends,
            unique_objects: sends.min(1),
            accepted_objects: sends.min(1),
            effects: sends.min(1),
            conflicts: 0,
        }
    );
    assert_eq!(
        gov.counts().unwrap(),
        Counts {
            transmissions: objects,
            acceptances: objects,
            unique_objects: objects.min(1),
            accepted_objects: objects.min(1),
            ..Counts::default()
        }
    );
    signing_order(root, &saved.fee, sends);
    if sends == 1 {
        assert!(fee.accepted_bytes(1).unwrap().as_ref() == Some(&saved.fee));
    }
    let first = if rpc { 1 } else { 2 };
    for n in first..first + objects {
        assert!(gov.accepted_bytes(n).unwrap().as_ref() == Some(&saved.object));
    }
    let held = crate::governance::proposal_fee::saved_reserve(root).unwrap();
    if saved.facts["payment"] == "Paid" {
        assert!(spent && held.0.is_empty() && held.1.is_empty());
    } else {
        assert!(held.0.len() == 2 && tx.input.iter().all(|i| held.0.contains(&i.previous_output)));
        let change =
            dashcore::Address::from_script(&tx.output[1].script_pubkey, Network::Testnet).unwrap();
        assert!(held.1.len() == 1 && held.1[0] == change.to_string());
    }
    saved
}

pub(super) fn controls(saved: &Record) {
    let mut tx: Transaction = deserialize(&saved.fee).unwrap();
    let item = GovernanceObject::decode(&saved.object).unwrap();
    let hash = commitment(&item);
    assert!(!amounts(&tx, hash, NETWORK_FEE + 1, CHANGE));
    assert!(!schedule(&item, END + 1));
    tx.output[1].value -= 1;
    assert!(!amounts(&tx, hash, NETWORK_FEE, CHANGE));
    tx.output[1].value += 1;
    tx.output.swap(0, 1);
    assert!(!amounts(&tx, hash, NETWORK_FEE, CHANGE));
    assert!(payment(&[0]).is_err() && object(&[0]).is_err());
    // Optional negative input for a separate invocation of the very same
    // binary. Never modify a wallet, a receipt or the transport's behavior.
    let reported_fee = match std::env::var_os("EVOLITE_PROPOSAL_WRONG_FEE") {
        None => NETWORK_FEE,
        Some(value) if value == "1" => NETWORK_FEE + 1,
        _ => panic!("invalid proposal control flag"),
    };
    tx.output.swap(0, 1);
    assert!(
        amounts(&tx, hash, reported_fee, CHANGE),
        "proposal fee disagrees with accepted inputs and outputs"
    );
}

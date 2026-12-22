//! Check the process, storage and transport harness together. This fixture has
//! no wallet logic and cannot establish that a payment recovered successfully.

pub(crate) mod coinjoin;
pub(crate) mod differential;
pub(crate) mod dpns;
mod generators;
pub(crate) mod identity;
pub(crate) mod masternode;
pub(crate) mod migration;
mod payment;
mod platform;
pub(crate) mod preview_signing;
mod process;
pub(crate) mod properties;
pub(crate) mod proposal;
pub(crate) mod reorg;
pub(crate) mod shared_masternodes;
#[cfg(feature = "pool")]
pub(crate) mod shielded;
pub(crate) mod state_model;
mod storage;
mod transport;
pub(crate) mod updates;
pub(crate) mod voting;

use std::{fs, io, path::Path};

use process::{Harness, Stop};
use rusqlite::Connection;
use transport::{Counts, Effect, Fault, Receiver, Reply, SdkAdapter};

const CHILD: &str = "reliability::fixture_child";
const REQUEST: u64 = 19;
const OBJECT: &[u8] = b"fixture-spend";

fn fixture_effects(bytes: &[u8]) -> io::Result<Effect> {
    if bytes != OBJECT {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(Effect::Payment {
        inputs: vec![vec![7]],
    })
}

fn check_client(path: &Path, expected: &str) {
    let mut db = storage::open_existing(path).unwrap();
    let tx = db.transaction().unwrap();
    storage::check_integrity(&tx).unwrap();
    let state: String = tx
        .query_one("SELECT state FROM probe", [], |row| row.get(0))
        .unwrap();
    assert_eq!(state, expected);
    tx.commit().unwrap();
}

#[test]
#[ignore = "only the process supervisor can supply a scenario"]
fn fixture_child() {
    process::child(|ctx| {
        let port = fs::read_to_string(ctx.root().join("receiver.port")).unwrap();
        let client = SdkAdapter::new(port.parse().unwrap());
        let path = ctx.db_path();
        match ctx.phase() {
            "send" => {
                let db = Connection::open(path).unwrap();
                let mode: String = db
                    .query_one("PRAGMA journal_mode=WAL", [], |row| row.get(0))
                    .unwrap();
                assert_eq!(mode, "wal");
                db.execute_batch(
                    "PRAGMA synchronous=FULL;
                     CREATE TABLE probe(state TEXT NOT NULL);
                     INSERT INTO probe VALUES ('before_reply');",
                )
                .unwrap();
                // Synthetic boundary events exercise the ledger, not a real signer.
                client.signer_entered().unwrap();
                let object = OBJECT;
                client.signer_completed().unwrap();
                client.signed_object_ready(object).unwrap();
                let reply = client.submit(REQUEST, object).unwrap();
                assert_eq!(reply, Reply::Accepted);
                assert_eq!(
                    db.execute("UPDATE probe SET state='after_reply'", [])
                        .unwrap(),
                    1
                );
            }
            "first_open" => {
                check_client(&path, "before_reply");
                assert_eq!(
                    client.lookup(REQUEST + 1, OBJECT).unwrap(),
                    Reply::Unavailable
                );
            }
            "second_open" => {
                check_client(&path, "before_reply");
                assert_eq!(client.lookup(REQUEST + 2, OBJECT).unwrap(), Reply::NotFound);
            }
            _ => panic!("unexpected fixture phase"),
        }
    });
}

fn check_receiver(receiver: &Receiver) -> io::Result<()> {
    assert_eq!(
        receiver.counts()?,
        Counts {
            signer_entered: 1,
            signer_completed: 1,
            signed_object_ready: 1,
            ready_objects: 1,
            conflicts: 0,
            transmissions: 1,
            acceptances: 1,
            unique_objects: 1,
            accepted_objects: 1,
            effects: 1,
        }
    );
    Ok(())
}

#[test]
fn suppressed_reply_is_durable_across_two_new_clients() -> io::Result<()> {
    let mut harness = Harness::new()?;
    let root = harness.root().to_owned();
    let receiver = Receiver::start(
        &root.join("receiver.sqlite"),
        [
            (REQUEST, Fault::Suppress),
            (REQUEST + 1, Fault::Unavailable),
            (REQUEST + 2, Fault::NotFound),
        ],
        fixture_effects,
    )?;
    fs::write(root.join("receiver.port"), receiver.port().to_string())?;
    let mut probe = || receiver.try_suppressed(REQUEST);
    harness.run(CHILD, "send", Stop::Receiver(&mut probe))?;
    check_receiver(&receiver)?;
    for phase in ["first_open", "second_open"] {
        harness.run(CHILD, phase, Stop::Finish)?;
        check_receiver(&receiver)?;
    }
    receiver.finish()?;
    harness.close()?;
    assert!(!root.try_exists()?);
    Ok(())
}

#[test]
fn delivered_reply_cannot_satisfy_the_suppression_barrier() -> io::Result<()> {
    let mut harness = Harness::new()?;
    let root = harness.root();
    let receiver = Receiver::start(
        &root.join("receiver.sqlite"),
        [(REQUEST, Fault::Reply)],
        fixture_effects,
    )?;
    fs::write(root.join("receiver.port"), receiver.port().to_string())?;
    // Fail on the first spurious event, even if the child exits in the same poll.
    let mut probe = || match receiver.try_suppressed(REQUEST)? {
        true => Err(io::Error::other("delivered reply reported as suppressed")),
        false => Ok(false),
    };
    let error = harness
        .run(CHILD, "send", Stop::Receiver(&mut probe))
        .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
    check_client(&harness.db_path(), "after_reply");
    check_receiver(&receiver)?;
    assert!(!receiver.try_suppressed(REQUEST)?);
    receiver.finish()?;
    harness.close()
}

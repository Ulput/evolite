//! Only the parent opens the ledger. A single FULL-synchronous insert stores the
//! observed bytes, the decision and the independently decoded set of spent inputs.
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::Path;

use rusqlite::{Connection, OpenFlags, params};

use super::{COMPLETED, Counts, ENTERED, Effect, Effects, LOOKUP, PLATFORM, READY, SUBMIT};

pub(super) fn open(path: &Path, create: bool) -> io::Result<Connection> {
    if !path.is_absolute() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    if create {
        std::fs::File::create_new(path)?;
    }
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)
        .map_err(io::Error::other)?;
    db.execute_batch("PRAGMA synchronous=FULL;")
        .map_err(io::Error::other)?;
    let sync: u32 = db
        .query_row("PRAGMA synchronous", [], |row| row.get(0))
        .map_err(io::Error::other)?;
    if sync != 2 {
        return Err(io::Error::other("durable receipts unavailable"));
    }
    if create {
        db.execute_batch(
            "CREATE TABLE events (
                 seq INTEGER PRIMARY KEY,
                 kind INTEGER NOT NULL,
                 request BLOB,
                 protocol INTEGER,
                 body BLOB NOT NULL,
                 accepted INTEGER NOT NULL,
                 inputs BLOB NOT NULL,
                 valid INTEGER NOT NULL
             );",
        )
        .map_err(io::Error::other)?;
    }
    verify(&db)?;
    Ok(db)
}

pub(super) fn verify(db: &Connection) -> io::Result<()> {
    let bad: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM events WHERE NOT valid)",
            [],
            |row| row.get(0),
        )
        .map_err(io::Error::other)?;
    if bad {
        return Err(io::Error::other("invalid transport evidence"));
    }
    counts(db)?;
    Ok(())
}

pub(super) struct Event<'a> {
    pub kind: u8,
    pub id: Option<u64>,
    pub protocol: Option<u32>,
    pub body: &'a [u8],
    pub accepted: bool,
    pub valid: bool,
}

type Inputs = BTreeSet<Vec<u8>>;

fn classify(event: &Event<'_>, effects: Effects) -> io::Result<Inputs> {
    if !matches!(event.kind, READY | SUBMIT | PLATFORM) {
        return Ok(Inputs::new());
    }
    let Effect::Payment { inputs } = effects(event.body)? else {
        return Ok(Inputs::new());
    };
    let size = inputs.len();
    let unique: Inputs = inputs.into_iter().collect();
    if size == 0 || unique.len() != size || unique.iter().any(Vec::is_empty) {
        return Err(io::Error::other("ambiguous payment inputs"));
    }
    Ok(unique)
}

pub(super) fn record(db: &Connection, event: Event<'_>, effects: Effects) -> io::Result<()> {
    let request = event.id.map(u64::to_be_bytes);
    let request = request.as_ref().map(|bytes| &bytes[..]);
    let invalid_context: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM events WHERE request = ?1 OR protocol <> ?2)",
            params![request, event.protocol],
            |row| row.get(0),
        )
        .map_err(io::Error::other)?;
    let inputs = classify(&event, effects);
    let valid = event.valid && !invalid_context && inputs.is_ok();
    let encoded = serde_json::to_vec(&inputs.as_ref().ok()).map_err(io::Error::other)?;
    // Append even on a reused request number, script violation or failed classification.
    // These are observations of the caller, not uniqueness constraints on what it may send.
    db.execute(
        "INSERT INTO events(kind, request, protocol, body, accepted, inputs, valid)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            event.kind,
            request,
            event.protocol,
            event.body,
            event.accepted && valid,
            encoded,
            valid
        ],
    )
    .map_err(io::Error::other)?;
    inputs.map(drop)?;
    if !valid {
        return Err(io::Error::other("invalid transport event"));
    }
    Ok(())
}

#[derive(Default)]
struct Object {
    ready: bool,
    sent: bool,
    accepted: bool,
    inputs: Inputs,
}

pub(super) fn counts(db: &Connection) -> io::Result<Counts> {
    let mut statement = db
        .prepare("SELECT kind, protocol, body, accepted, inputs FROM events ORDER BY seq")
        .map_err(io::Error::other)?;
    let rows = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, u8>(0)?,
                row.get::<_, Option<u32>>(1)?,
                row.get::<_, Vec<u8>>(2)?,
                row.get::<_, bool>(3)?,
                row.get::<_, Vec<u8>>(4)?,
            ))
        })
        .map_err(io::Error::other)?;
    let mut counts = Counts::default();
    let mut protocol = None;
    let mut objects = BTreeMap::<Vec<u8>, Object>::new();
    for row in rows {
        let (kind, version, body, accepted, encoded) = row.map_err(io::Error::other)?;
        match kind {
            ENTERED => counts.signer_entered += 1,
            COMPLETED => counts.signer_completed += 1,
            LOOKUP => {}
            READY | SUBMIT | PLATFORM => {
                if let Some(version) = version
                    && protocol.replace(version).is_some_and(|old| old != version)
                {
                    return Err(io::Error::other("mixed wire contexts"));
                }
                let inputs: Inputs = serde_json::from_slice(&encoded).map_err(io::Error::other)?;
                let object = objects.entry(body).or_default();
                if (object.sent || object.ready) && object.inputs != inputs {
                    return Err(io::Error::other("inconsistent effect classification"));
                }
                object.inputs = inputs;
                if kind == READY {
                    counts.signed_object_ready += 1;
                    object.ready = true;
                } else {
                    counts.transmissions += 1;
                    counts.acceptances += u64::from(accepted);
                    object.sent = true;
                    object.accepted |= accepted;
                }
            }
            _ => return Err(io::ErrorKind::InvalidData.into()),
        }
    }
    let mut payments: Vec<&Inputs> = Vec::new();
    let mut accepted = Vec::new();
    for object in objects.values() {
        counts.ready_objects += u64::from(object.ready);
        counts.unique_objects += u64::from(object.sent);
        counts.accepted_objects += u64::from(object.accepted);
        if !object.inputs.is_empty() {
            for other in &payments {
                counts.conflicts += u64::from(!other.is_disjoint(&object.inputs));
            }
            payments.push(&object.inputs);
            if object.accepted {
                accepted.push(&object.inputs);
            }
        }
    }
    counts.effects = compatible(&accepted)?;
    Ok(counts)
}

// A conflict is not transitive: {a}, {a,b}, {b} can make two payments.
// Bound the exponential search for these small, isolated scenarios. Never guess.
fn compatible(payments: &[&Inputs]) -> io::Result<u64> {
    if payments.len() > 20 {
        return Err(io::Error::other(
            "payment fixture exceeds exact search limit",
        ));
    }
    let Some((first, rest)) = payments.split_first() else {
        return Ok(0);
    };
    let compatible_rest: Vec<_> = rest
        .iter()
        .copied()
        .filter(|other| other.is_disjoint(first))
        .collect();
    let including = 1 + compatible(&compatible_rest)?;
    if compatible_rest.len() == rest.len() {
        return Ok(including);
    }
    Ok(including.max(compatible(rest)?))
}

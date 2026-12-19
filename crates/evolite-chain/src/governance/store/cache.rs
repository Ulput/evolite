use super::{Id, Result, Store, StoreError, digest, expire_cache, point, read_point};
use evolite_gov::{GovernanceObject, MAX_MONEY, validate_proposal};
use key_wallet::dashcore::OutPoint;
use rusqlite::{OptionalExtension, Transaction, params};

const MAX_OBJECTS: usize = 4096;
const MAX_OBJECT_BYTES: usize = 32 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct ProofRecord {
    pub object_hash: Id,
    pub txid: Id,
    pub block_hash: Id,
    pub height: u32,
    pub vout: u32,
    pub amount: u64,
    pub checked_anchor: Id,
    pub checked_at: i64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct OutpointRecord {
    pub outpoint: OutPoint,
    pub pro_tx_hash: Id,
    pub voting_key_id: [u8; 20],
    pub operator_key: [u8; 48],
    pub is_evonode: bool,
    pub active: bool,
    pub checked_height: u32,
}

impl Store {
    fn check_object(&self, object: &GovernanceObject, end_epoch: i64) -> Result<()> {
        if !object.is_proposal() {
            return Err(StoreError::Invalid);
        }
        let fields = validate_proposal(&object.data, self.params.network, 0, false, true)
            .map_err(|_| StoreError::Invalid)?;
        if fields.end_epoch != end_epoch {
            return Err(StoreError::Invalid);
        }
        Ok(())
    }

    pub fn save_object(&self, object: &GovernanceObject, end_epoch: i64, now: i64) -> Result<()> {
        self.check_object(object, end_epoch)?;
        if end_epoch <= now {
            return Err(StoreError::Invalid);
        }
        let raw = object.encode().map_err(|_| StoreError::Invalid)?;
        let key = digest(&raw);
        let tx = self.write()?;
        if tx.execute(
            "UPDATE objects SET last_seen=?1 WHERE digest=?2",
            params![now, key],
        )? == 0
        {
            make_room(&tx, raw.len(), now)?;
            tx.execute(
                "INSERT INTO objects(hash,digest,collateral,raw,first_seen,last_seen,end_epoch)
                 VALUES (?1,?2,?3,?4,?5,?5,?6)",
                params![
                    object.hash(),
                    key,
                    object.collateral_hash,
                    raw,
                    now,
                    end_epoch
                ],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn objects(&self) -> Result<Vec<GovernanceObject>> {
        let mut stmt = self.db.prepare(
            "SELECT o.hash,o.digest,o.raw,o.end_epoch,o.collateral FROM objects o
             LEFT JOIN proofs p ON p.hash=o.hash
             WHERE p.digest IS NULL OR p.digest=o.digest ORDER BY o.first_seen,o.digest",
        )?;
        let mut rows = stmt.query([])?;
        let mut result = Vec::new();
        let mut remaining = MAX_OBJECT_BYTES;
        while let Some(row) = rows.next()? {
            let raw = row.get_ref(2)?.as_blob().map_err(|_| StoreError::Invalid)?;
            remaining = remaining
                .checked_sub(raw.len())
                .ok_or(StoreError::Capacity)?;
            if result.len() >= MAX_OBJECTS || digest(raw) != row.get::<_, Id>(1)? {
                return Err(StoreError::Invalid);
            }
            let object = GovernanceObject::decode(raw).map_err(|_| StoreError::Invalid)?;
            if object.hash() != row.get::<_, Id>(0)?
                || object.collateral_hash != row.get::<_, Id>(4)?
            {
                return Err(StoreError::Invalid);
            }
            self.check_object(&object, row.get(3)?)?;
            result.push(object);
        }
        Ok(result)
    }

    pub fn first_seen(&self, hash: Id) -> Result<i64> {
        Ok(self.db.query_row(
            "SELECT min(first_seen) FROM objects WHERE hash=?1",
            [hash],
            |r| r.get(0),
        )?)
    }

    /// The caller has verified the block, transaction and script. Pin this evidence
    /// to the exact candidate, never to the inventory hash in isolation.
    pub fn save_proof(&self, object: &GovernanceObject, proof: &ProofRecord) -> Result<()> {
        let raw = object.encode().map_err(|_| StoreError::Invalid)?;
        if proof.object_hash != object.hash()
            || proof.txid != object.collateral_hash
            || !(self.params.proposal_fee..=MAX_MONEY).contains(&proof.amount)
        {
            return Err(StoreError::Invalid);
        }
        let tx = self.write()?;
        let inserted = tx.execute(
            "INSERT INTO proofs(hash,digest,txid,block_hash,height,vout,amount,anchor,checked_at)
             SELECT o.hash,o.digest,o.collateral,?4,?5,?6,?7,m.anchor,?9 FROM objects o,meta m
             WHERE o.hash=?1 AND o.digest=?2 AND o.collateral=?3 AND m.anchor=?8
                AND m.tip_height>=?5+?10-1
             ON CONFLICT(hash) DO UPDATE SET checked_at=excluded.checked_at
                WHERE proofs.digest=excluded.digest AND proofs.block_hash=excluded.block_hash
                  AND proofs.height=excluded.height AND proofs.vout=excluded.vout
                  AND proofs.amount=excluded.amount",
            params![
                proof.object_hash,
                digest(&raw),
                proof.txid,
                proof.block_hash,
                proof.height,
                proof.vout,
                i64::try_from(proof.amount).map_err(|_| StoreError::Invalid)?,
                proof.checked_anchor,
                proof.checked_at,
                self.params.fee_confirmations
            ],
        )?;
        if inserted != 1 {
            return Err(StoreError::Conflict);
        }
        tx.commit()?;
        Ok(())
    }

    pub fn proof(&self, hash: Id, anchor: Id) -> Result<Option<ProofRecord>> {
        let mut stmt = self.db.prepare(
            "SELECT p.txid,p.block_hash,p.height,p.vout,p.amount,p.checked_at,o.raw,o.digest,o.end_epoch
             FROM proofs p JOIN objects o ON p.digest=o.digest AND p.hash=o.hash AND p.txid=o.collateral
             JOIN meta m ON m.anchor=p.anchor AND m.tip_height>=p.height+?3-1
             WHERE p.hash=?1 AND p.anchor=?2",
        )?;
        let mut rows = stmt.query(params![hash, anchor, self.params.fee_confirmations])?;
        let Some(row) = rows.next()? else {
            return Ok(None);
        };
        let raw = row.get_ref(6)?.as_blob().map_err(|_| StoreError::Invalid)?;
        let object = GovernanceObject::decode(raw).map_err(|_| StoreError::Invalid)?;
        self.check_object(&object, row.get(8)?)?;
        let proof = ProofRecord {
            object_hash: hash,
            txid: row.get(0)?,
            block_hash: row.get(1)?,
            height: row.get(2)?,
            vout: row.get(3)?,
            amount: u64::try_from(row.get::<_, i64>(4)?).map_err(|_| StoreError::Invalid)?,
            checked_anchor: anchor,
            checked_at: row.get(5)?,
        };
        if object.hash() != hash
            || proof.txid != object.collateral_hash
            || digest(raw) != row.get::<_, Id>(7)?
            || !(self.params.proposal_fee..=MAX_MONEY).contains(&proof.amount)
        {
            return Err(StoreError::Invalid);
        }
        Ok(Some(proof))
    }

    pub fn replace_outpoints(&self, anchor: Id, entries: &[OutpointRecord]) -> Result<()> {
        let tx = self.write()?;
        let tip = tx
            .query_row(
                "SELECT tip_height FROM meta WHERE anchor=?1",
                [anchor],
                |r| r.get::<_, u32>(0),
            )
            .optional()?
            .ok_or(StoreError::Conflict)?;
        tx.execute("DELETE FROM vote_outpoints", [])?;
        {
            let mut stmt = tx.prepare(
                "INSERT INTO vote_outpoints(outpoint,pro_tx_hash,voting_key_id,operator_key,is_evonode,active,checked_height)
                 VALUES (?1,?2,?3,?4,?5,?6,?7)",
            )?;
            for entry in entries {
                if entry.checked_height != tip {
                    return Err(StoreError::Conflict);
                }
                stmt.execute(params![
                    point(entry.outpoint),
                    entry.pro_tx_hash,
                    entry.voting_key_id,
                    entry.operator_key,
                    entry.is_evonode,
                    entry.active,
                    tip
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn outpoints(&self, anchor: Id) -> Result<Vec<OutpointRecord>> {
        let mut stmt = self.db.prepare(
            "SELECT outpoint,pro_tx_hash,voting_key_id,operator_key,is_evonode,active,checked_height
             FROM vote_outpoints JOIN meta ON tip_height=checked_height WHERE anchor=?1",
        )?;
        let mut rows = stmt.query([anchor])?;
        let mut result = Vec::new();
        while let Some(r) = rows.next()? {
            result.push(OutpointRecord {
                outpoint: read_point(r.get(0)?)?,
                pro_tx_hash: r.get(1)?,
                voting_key_id: r.get(2)?,
                operator_key: r.get(3)?,
                is_evonode: r.get(4)?,
                active: r.get(5)?,
                checked_height: r.get(6)?,
            });
        }
        Ok(result)
    }

    /// Only reject the exact malformed wire payload. The inventory hash omits
    /// signature bytes and, for proposals, the collateral reference.
    pub fn reject(&self, wire_digest: Id, now: i64) -> Result<()> {
        let tx = self.write()?;
        tx.execute(
            "INSERT INTO rejected VALUES (?1,?2)
             ON CONFLICT(digest) DO UPDATE SET seen_at=excluded.seen_at",
            params![wire_digest, now],
        )?;
        tx.execute(
            "DELETE FROM rejected WHERE rowid IN
             (SELECT rowid FROM rejected ORDER BY seen_at LIMIT max(0,(SELECT count(*) FROM rejected)-100000))",
            [],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn is_rejected(&self, wire_digest: Id) -> Result<bool> {
        Ok(self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM rejected WHERE digest=?1)",
            [wire_digest],
            |r| r.get(0),
        )?)
    }
}

fn make_room(tx: &Transaction<'_>, bytes: usize, now: i64) -> Result<()> {
    // Compare the nonnegative SQL aggregates directly. Adding an untrusted
    // length to a full sum inside SQLite can silently promote the result to REAL.
    let remaining = MAX_OBJECT_BYTES
        .checked_sub(bytes)
        .ok_or(StoreError::Capacity)?;
    let max_count = i64::try_from(MAX_OBJECTS).map_err(|_| StoreError::Capacity)?;
    let max_bytes = i64::try_from(remaining).map_err(|_| StoreError::Capacity)?;
    let mut expired = false;
    loop {
        let free: bool = tx.query_row(
            "SELECT count(*)<?1 AND coalesce(sum(length(raw)),0)<=?2 FROM objects",
            params![max_count, max_bytes],
            |r| r.get(0),
        )?;
        if free {
            return Ok(());
        }
        if !expired {
            expire_cache(tx, now)?;
            expired = true;
            continue;
        }
        let removed = tx.execute(
            "DELETE FROM objects WHERE digest=(
              SELECT o.digest FROM objects o WHERE
                NOT EXISTS(SELECT 1 FROM votes v WHERE v.hash=o.hash) AND
                NOT EXISTS(SELECT 1 FROM own_votes v WHERE v.hash=o.hash) AND
                NOT EXISTS(SELECT 1 FROM proofs p WHERE p.digest=o.digest)
              ORDER BY last_seen ASC LIMIT 1)",
            [],
        )?;
        if removed == 0 {
            return Err(StoreError::Capacity);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::governance::store::tests::{Sandbox, candidate};

    #[test]
    fn oversized_cache_requests_do_not_evict_anything_or_wrap() {
        let dir = Sandbox::new();
        let store = dir.open();
        let object = candidate(1);
        store.save_object(&object, 20_000, 500).unwrap();
        let tx = store.write().unwrap();
        let size = object.encode().unwrap().len();
        for bytes in [MAX_OBJECT_BYTES + 1, usize::MAX] {
            assert_eq!(make_room(&tx, bytes, 501), Err(StoreError::Capacity));
        }
        let count = || {
            tx.query_row("SELECT count(*) FROM objects", [], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap()
        };
        assert_eq!(count(), 1);
        make_room(&tx, MAX_OBJECT_BYTES - size, 501).unwrap();
        assert_eq!(count(), 1);
        make_room(&tx, MAX_OBJECT_BYTES - size + 1, 501).unwrap();
        assert_eq!(count(), 0);
    }
}

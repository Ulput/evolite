use super::{Id, Result, Store, StoreError, digest, point, read_point, wallet_id};
use evolite_gov::{GovernanceVote, VoteOutcome, VoteSignal};
use key_wallet::dashcore::OutPoint;
use rusqlite::{OptionalExtension, Transaction, params};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum VoteState {
    Verified = 1,
    UnresolvedOutpoint = 2,
    WrongKey = 3,
    Stale = 4,
    Malformed = 5,
}

pub struct VoteRecord {
    pub vote: GovernanceVote,
    pub state: VoteState,
}

pub struct OwnVote {
    pub outpoint: OutPoint,
    pub time: i64,
    pub outcome: VoteOutcome,
    pub vote_hash: Id,
    pub wire_digest: Id,
    pub sent_at: i64,
    pub accepted: u8,
    pub confirmed: u8,
    pub observed: bool,
    pub announced: Vec<Id>,
}

fn funding_bytes(vote: &GovernanceVote) -> Result<Vec<u8>> {
    if vote.signal != VoteSignal::Funding || vote.signature.len() != 65 {
        return Err(StoreError::Invalid);
    }
    vote.encode().map_err(|_| StoreError::Invalid)
}

fn pending_matches(tx: &Transaction<'_>, vote_hash: Id, raw: &[u8]) -> Result<bool> {
    let own = tx
        .query_row(
            "SELECT wire_digest,confirmed FROM own_votes WHERE vote_hash=?1",
            [vote_hash],
            |r| Ok((r.get::<_, Id>(0)?, r.get::<_, u8>(1)?)),
        )
        .optional()?;
    Ok(own.is_none_or(|(expected, echoes)| echoes >= 1 && expected == digest(raw)))
}

impl Store {
    /// A tip change may invalidate the old signer without changing the inventory hash.
    /// Never change the classification of a replacement that raced this check.
    pub fn reclassify_vote(&self, vote: &GovernanceVote, state: VoteState) -> Result<()> {
        let raw = funding_bytes(vote)?;
        let tx = self.write()?;
        if state == VoteState::Verified && !pending_matches(&tx, vote.vote_hash(), &raw)? {
            return Err(StoreError::Conflict);
        }
        if tx.execute(
            "UPDATE votes SET state=?1 WHERE vote_hash=?2 AND raw=?3",
            params![state as u8, vote.vote_hash(), raw],
        )? != 1
        {
            return Err(StoreError::Conflict);
        }
        tx.commit()?;
        Ok(())
    }

    /// Only verified votes can displace an existing verified vote. The caller
    /// verifies the live signing key again on every tip or membership change.
    pub fn save_vote(&self, vote: &GovernanceVote, state: VoteState, now: i64) -> Result<bool> {
        let raw = funding_bytes(vote)?;
        if state == VoteState::WrongKey {
            // Membership can change. A different tip may authenticate these bytes.
            return Ok(false);
        }
        if state == VoteState::Malformed {
            self.reject(digest(&raw), now)?;
            return Ok(false);
        }
        let hash = vote.vote_hash();
        let tx = self.write()?;
        if !pending_matches(&tx, hash, &raw)? {
            return Ok(false);
        }
        let changed = tx.execute(
            "INSERT INTO votes(hash,outpoint,vote_hash,raw,time,outcome,state,received_at)
             SELECT ?1,?2,?3,?4,?5,?6,?7,?8
             WHERE EXISTS(SELECT 1 FROM objects WHERE hash=?1 AND end_epoch>?8)
             ON CONFLICT(hash,outpoint) DO UPDATE SET
               vote_hash=excluded.vote_hash,raw=excluded.raw,time=excluded.time,
               outcome=excluded.outcome,state=excluded.state,
               received_at=CASE WHEN votes.vote_hash=excluded.vote_hash AND votes.state=1
                  THEN votes.received_at ELSE excluded.received_at END
             WHERE (votes.state<>1 AND excluded.state=1)
               OR ((votes.state<>1 OR excluded.state=1)
                 AND (excluded.time,excluded.outcome)>(votes.time,votes.outcome))",
            params![
                vote.parent_hash,
                point(vote.outpoint),
                hash,
                raw,
                vote.time,
                vote.outcome as u8,
                state as u8,
                now
            ],
        )?;
        let over: bool = tx.query_row(
            "SELECT vote_count>500000 OR vote_bytes>134217728 FROM meta",
            [],
            |r| r.get(0),
        )?;
        if over {
            return Err(StoreError::Capacity);
        }
        if state == VoteState::Verified {
            tx.execute(
                "UPDATE own_votes SET observed=1 WHERE vote_hash=?1
                 AND EXISTS(SELECT 1 FROM votes WHERE vote_hash=?1 AND raw=?2 AND state=1)",
                params![hash, raw],
            )?;
        }
        tx.execute("DELETE FROM orphans WHERE digest=?1", [digest(&raw)])?;
        tx.commit()?;
        Ok(changed != 0)
    }

    pub fn votes(&self, hash: Id) -> Result<Vec<VoteRecord>> {
        let mut stmt = self
            .db
            .prepare("SELECT raw,vote_hash,outpoint,time,outcome,state FROM votes WHERE hash=?1")?;
        let mut rows = stmt.query([hash])?;
        let mut result = Vec::new();
        while let Some(r) = rows.next()? {
            let raw = r.get_ref(0)?.as_blob().map_err(|_| StoreError::Invalid)?;
            let vote = GovernanceVote::decode(raw).map_err(|_| StoreError::Invalid)?;
            if vote.parent_hash != hash
                || vote.vote_hash() != r.get::<_, Id>(1)?
                || vote.outpoint != read_point(r.get(2)?)?
                || vote.time != r.get::<_, i64>(3)?
                || vote.outcome as u8 != r.get::<_, u8>(4)?
                || funding_bytes(&vote)? != raw
            {
                return Err(StoreError::Invalid);
            }
            let state = match r.get::<_, u8>(5)? {
                1 => VoteState::Verified,
                2 => VoteState::UnresolvedOutpoint,
                3 => VoteState::WrongKey,
                4 => VoteState::Stale,
                5 => VoteState::Malformed,
                _ => return Err(StoreError::Invalid),
            };
            result.push(VoteRecord { vote, state });
        }
        Ok(result)
    }

    pub fn last_sent(&self, hash: Id, outpoint: OutPoint) -> Result<Option<i64>> {
        Ok(self.db.query_row(
            "SELECT max(sent_at) FROM own_votes WHERE hash=?1 AND outpoint=?2",
            params![hash, point(outpoint)],
            |r| r.get(0),
        )?)
    }

    /// Old unconfirmed receipts remain as replay guards. Only a current,
    /// unresolved receipt should keep background synchronization running.
    pub fn has_pending_votes(&self, wallet: &str) -> Result<bool> {
        wallet_id(wallet)?;
        Ok(self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM own_votes v WHERE v.wallet=?1 AND v.observed=0
             AND NOT EXISTS(SELECT 1 FROM own_votes newer
                 WHERE newer.wallet=v.wallet AND newer.hash=v.hash
                   AND newer.outpoint=v.outpoint AND newer.sent_at>v.sent_at)
             AND NOT EXISTS(SELECT 1 FROM votes current
                 WHERE current.hash=v.hash AND current.outpoint=v.outpoint AND current.state=1
                   AND (current.time,current.outcome)>(v.time,v.outcome)))",
            [wallet],
            |r| r.get(0),
        )?)
    }

    /// Commit the entire batch before relay. The three exclusion tags are
    /// domain-separated digests, never peer addresses or a reconnect list.
    pub fn record_own_votes(
        &self,
        wallet: &str,
        votes: &[GovernanceVote],
        sent_at: i64,
        announced: &[Id],
    ) -> Result<()> {
        wallet_id(wallet)?;
        if votes.is_empty()
            || votes.iter().any(|vote| vote.outcome == VoteOutcome::None)
            || announced.len() != 3
            || announced[0] == announced[1]
            || announced[1] == announced[2]
            || announced[0] == announced[2]
        {
            return Err(StoreError::Invalid);
        }
        let tags = announced.concat();
        let tx = self.write()?;
        for vote in votes {
            let raw = funding_bytes(vote)?;
            if vote.parent_hash != votes[0].parent_hash || vote.outcome != votes[0].outcome {
                return Err(StoreError::Invalid);
            }
            let last = self.last_sent(vote.parent_hash, vote.outpoint)?;
            if last.is_some_and(|at| sent_at.saturating_sub(at) < self.params.update_min) {
                return Err(StoreError::Cooldown);
            }
            let changed = tx.execute(
                "INSERT INTO own_votes(wallet,hash,outpoint,vote_hash,wire_digest,time,outcome,sent_at,announced)
                 SELECT ?1,?2,?3,?4,?5,?6,?7,?8,?9
                 WHERE EXISTS(SELECT 1 FROM objects WHERE hash=?2 AND end_epoch>?8)",
                params![wallet,vote.parent_hash,point(vote.outpoint),vote.vote_hash(),
                    digest(&raw),vote.time,vote.outcome as u8,sent_at,tags],
            )?;
            if changed == 0 {
                return Err(StoreError::Conflict);
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn update_delivery(&self, vote_hash: Id, accepted: u8, confirmed: u8) -> Result<()> {
        if accepted > 3 || confirmed > 2 {
            return Err(StoreError::Invalid);
        }
        // Never add counters from separate sessions. They may share the same peer.
        if self.db.execute(
            "UPDATE own_votes SET accepted=max(accepted,?2),confirmed=max(confirmed,?3) WHERE vote_hash=?1",
            params![vote_hash,accepted,confirmed],
        )? != 1 {
            return Err(StoreError::Conflict);
        }
        Ok(())
    }

    pub fn own_votes(&self, wallet: &str, hash: Id) -> Result<Vec<OwnVote>> {
        wallet_id(wallet)?;
        let mut stmt = self.db.prepare(
            "SELECT outpoint,time,outcome,vote_hash,wire_digest,sent_at,accepted,confirmed,observed,announced
             FROM own_votes AS v WHERE wallet=?1 AND hash=?2
               AND NOT EXISTS (SELECT 1 FROM own_votes AS newer
                   WHERE newer.wallet=v.wallet AND newer.hash=v.hash
                   AND newer.outpoint=v.outpoint AND newer.sent_at>v.sent_at)",
        )?;
        let mut rows = stmt.query(params![wallet, hash])?;
        let mut result = Vec::new();
        while let Some(r) = rows.next()? {
            let outcome = match r.get::<_, u8>(2)? {
                1 => VoteOutcome::Yes,
                2 => VoteOutcome::No,
                3 => VoteOutcome::Abstain,
                _ => return Err(StoreError::Invalid),
            };
            let tags = r.get::<_, [u8; 96]>(9)?;
            let announced = tags.as_chunks::<32>().0.to_vec();
            let own = OwnVote {
                outpoint: read_point(r.get(0)?)?,
                time: r.get(1)?,
                outcome,
                vote_hash: r.get(3)?,
                wire_digest: r.get(4)?,
                sent_at: r.get(5)?,
                accepted: r.get(6)?,
                confirmed: r.get(7)?,
                observed: r.get(8)?,
                announced,
            };
            let vote = GovernanceVote {
                outpoint: own.outpoint,
                parent_hash: hash,
                signal: VoteSignal::Funding,
                time: own.time,
                outcome,
                signature: Vec::new(),
            };
            if vote.vote_hash() != own.vote_hash
                || own.confirmed > 2
                || own.accepted > 3
                || (own.observed && own.confirmed == 0)
            {
                return Err(StoreError::Invalid);
            }
            result.push(own);
        }
        Ok(result)
    }

    /// The connection also caps submissions per peer. The shared store enforces
    /// the aggregate cap without retaining peer identities.
    pub fn stash_orphan(&self, vote: &GovernanceVote, now: i64) -> Result<()> {
        let raw = funding_bytes(vote)?;
        let tx = self.write()?;
        tx.execute("DELETE FROM orphans WHERE expires_at<=?1", [now])?;
        tx.execute(
            "INSERT INTO orphans VALUES (?1,?2,?3,?4) ON CONFLICT(digest) DO NOTHING",
            params![
                digest(&raw),
                vote.parent_hash,
                raw,
                now.saturating_add(self.params.orphan_ttl)
            ],
        )?;
        if tx.query_row("SELECT count(*) FROM orphans", [], |r| r.get::<_, u32>(0))? > 10_000 {
            return Err(StoreError::Capacity);
        }
        tx.commit()?;
        Ok(())
    }

    pub fn orphans(&self, hash: Id, now: i64) -> Result<Vec<GovernanceVote>> {
        let mut stmt = self
            .db
            .prepare("SELECT raw,digest FROM orphans WHERE hash=?1 AND expires_at>?2")?;
        let mut rows = stmt.query(params![hash, now])?;
        let mut votes = Vec::new();
        while let Some(row) = rows.next()? {
            let raw = row.get_ref(0)?.as_blob().map_err(|_| StoreError::Invalid)?;
            let vote = GovernanceVote::decode(raw).map_err(|_| StoreError::Invalid)?;
            if vote.parent_hash != hash
                || digest(raw) != row.get::<_, Id>(1)?
                || funding_bytes(&vote)? != raw
            {
                return Err(StoreError::Invalid);
            }
            votes.push(vote);
        }
        Ok(votes)
    }
}

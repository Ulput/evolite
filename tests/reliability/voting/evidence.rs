//! Read the receiver's actual frames and the stopped client's journal
//! independently. Never decode either side through the voting service.
use super::super::storage;
use sha2::{Digest, Sha256};
use std::{fs, io, path::Path};

fn inventory_id(raw: &[u8]) -> [u8; 32] {
    // Core hashes a legacy input, then the parent, signal, outcome and time.
    // The wire puts outcome before signal and also carries a signature.
    let mut hash = Sha256::new();
    hash.update(&raw[..36]);
    hash.update([0, 255, 255, 255, 255]);
    hash.update(&raw[36..68]);
    hash.update(&raw[72..76]);
    hash.update(&raw[68..72]);
    hash.update(&raw[76..84]);
    Sha256::digest(hash.finalize()).into()
}

pub(super) fn inspect(root: &Path, accepted: [u8; 2], confirmed: [u8; 2]) -> io::Result<()> {
    let path = root.join("governance-testnet.sqlite");
    let received = [
        fs::read(root.join("first.vote"))?,
        fs::read(root.join("second.vote"))?,
    ];
    storage::inspect_databases(root, &[&path], |readers| {
        let db = &readers[0];
        let counts: (u32, u32, u32, u32, u32) = db.query_one(
            "SELECT count(*), count(DISTINCT hash), count(DISTINCT outpoint),
                    count(DISTINCT vote_hash), count(DISTINCT wire_digest) FROM own_votes",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )?;
        assert_eq!(
            counts,
            (2, 1, 2, 2, 2),
            "unexpected vote creation or replacement"
        );
        let total: u32 = db.query_one("SELECT count(*) FROM votes", [], |r| r.get(0))?;
        assert_eq!(total, u32::from(confirmed[0] + confirmed[1]));
        for (i, raw) in received.iter().enumerate() {
            assert_eq!(raw.len(), 150);
            assert!(raw[..32] == [i as u8 + 1; 32] && raw[32..36] == [0; 4]);
            assert!(raw[68..72] == 3_i32.to_le_bytes());
            assert!(raw[72..76] == 1_i32.to_le_bytes());
            assert!(raw[76..84] == 10_000_i64.to_le_bytes() && raw[84] == 65);
            let digest: [u8; 32] = Sha256::digest(raw).into();
            let id = inventory_id(raw);
            let row: (u8, u8, bool, bool) = db.query_one(
                "SELECT accepted, confirmed, observed, EXISTS(
                    SELECT 1 FROM votes v WHERE v.vote_hash=o.vote_hash AND v.raw=?5
                      AND v.outpoint=o.outpoint AND v.hash=o.hash AND v.state=1
                      AND v.time=o.time AND v.outcome=o.outcome)
                 FROM own_votes o WHERE outpoint=?1 AND hash=?2 AND vote_hash=?3
                   AND wire_digest=?4 AND time=10000 AND sent_at=10000 AND outcome=3
                   AND length(announced)=96",
                rusqlite::params![&raw[..36], &raw[36..68], id, digest, raw],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )?;
            let observed = confirmed[i] != 0;
            assert_eq!(row, (accepted[i], confirmed[i], observed, observed));
        }
        Ok(())
    })
}

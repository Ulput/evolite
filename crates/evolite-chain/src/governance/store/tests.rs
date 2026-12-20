use super::*;
use evolite_gov::{
    GovernanceObject, GovernanceVote, ProposalDraft, ProposalWindow, VoteOutcome, proposal_object,
};
use key_wallet::dashcore::{Address, PubkeyHash, Txid, address::Payload};
use std::path::PathBuf;

pub(in crate::governance) struct Sandbox(PathBuf);

impl Sandbox {
    pub(in crate::governance) fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "governance-{}-{:016x}",
            std::process::id(),
            getrandom::u64().unwrap(),
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }

    pub(in crate::governance) fn open(&self) -> Store {
        Store::open(self.path(), Network::Testnet).unwrap()
    }

    pub(in crate::governance) fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        if let Err(error) = std::fs::remove_dir_all(&self.0)
            && !std::thread::panicking()
        {
            panic!("sandbox cleanup failed: {:?}", error.kind());
        }
    }
}

const END: i64 = 20_000;

pub(in crate::governance) fn candidate(fee: u8) -> GovernanceObject {
    let draft = ProposalDraft {
        name: "support".into(),
        url: "https://example.org/support".into(),
        payment_address: Address::new(
            Network::Testnet,
            Payload::PubkeyHash(PubkeyHash::from_byte_array([7; 20])),
        )
        .to_string(),
        payment_amount: 200_000_000,
        payment_count: 1,
        first_superblock_height: 4000,
    };
    proposal_object(
        &draft,
        ProposalWindow {
            start_epoch: 1000,
            end_epoch: END,
        },
        500,
        [fee; 32],
    )
    .unwrap()
}

fn vote(hash: Id, time: i64, outcome: VoteOutcome) -> GovernanceVote {
    let mut vote = GovernanceVote::funding(
        OutPoint::new(Txid::from_byte_array([8; 32]), 2),
        hash,
        outcome,
        time,
    );
    // This store consumes the verifier's classification. Only the wire shape is relevant here.
    vote.signature = vec![6; 65];
    vote
}

#[test]
fn network_and_schema_mismatches_fail_closed_without_reinitializing() {
    let dir = Sandbox::new();
    let db = dir.open();
    db.set_tip(42, [1; 32]).unwrap();
    db.finish_sync([1; 32], 900).unwrap();
    assert!(db.last_sync().unwrap() == Some((42, [1; 32], 900)));
    let other = Store::open(&dir.0, Network::Mainnet).unwrap();
    assert!(other.last_sync().unwrap().is_none());
    db.db
        .execute("UPDATE meta SET network='mainnet'", [])
        .unwrap();
    assert!(matches!(
        Store::open(&dir.0, Network::Testnet),
        Err(StoreError::Invalid)
    ));
    db.db
        .execute("UPDATE meta SET network='testnet'", [])
        .unwrap();
    db.db.pragma_update(None, "user_version", 99).unwrap();
    assert!(matches!(
        Store::open(&dir.0, Network::Testnet),
        Err(StoreError::Invalid)
    ));
    assert!(db.last_sync().unwrap().is_some());
}

#[cfg(unix)]
#[test]
fn a_symlinked_parent_directory_opens_but_a_symlinked_database_file_stays_refused() {
    use std::os::unix::fs::symlink;

    let sandbox = Sandbox::new();
    let real = sandbox.path().join("real");
    std::fs::create_dir(&real).unwrap();
    let alias = sandbox.path().join("alias");
    symlink(&real, &alias).unwrap();
    let path = real.join("governance-testnet.sqlite");

    let db = Store::open(&alias, Network::Testnet).unwrap();
    db.set_tip(7, [2; 32]).unwrap();
    drop(db);
    assert!(path.is_file());
    assert!(
        Store::open_existing(&alias, Network::Testnet)
            .unwrap()
            .is_some()
    );

    std::fs::remove_file(&path).unwrap();
    let target = sandbox.path().join("target.sqlite");
    std::fs::write(&target, b"not a database").unwrap();
    symlink(&target, &path).unwrap();
    assert!(matches!(
        Store::open(&alias, Network::Testnet),
        Err(StoreError::Unavailable)
    ));
    assert!(matches!(
        Store::open_existing(&alias, Network::Testnet),
        Err(StoreError::Unavailable)
    ));
}

#[test]
fn proof_amount_accepts_only_the_verified_money_range_in_both_directions() {
    let dir = Sandbox::new();
    let db = dir.open();
    let object = candidate(1);
    db.save_object(&object, END, 500).unwrap();
    let mut proof = ProofRecord {
        object_hash: object.hash(),
        txid: object.collateral_hash,
        block_hash: [9; 32],
        height: 100,
        vout: 0,
        amount: evolite_gov::MAX_MONEY,
        checked_anchor: [3; 32],
        checked_at: 600,
    };
    db.set_tip(105, proof.checked_anchor).unwrap();
    let read = || db.proof(object.hash(), [3; 32]);
    for bad in [
        0,
        db.params.proposal_fee - 1,
        evolite_gov::MAX_MONEY + 1,
        u64::MAX,
    ] {
        proof.amount = bad;
        assert_eq!(db.save_proof(&object, &proof), Err(StoreError::Invalid));
        assert!(read().unwrap().is_none());
    }
    proof.amount = evolite_gov::MAX_MONEY;
    db.save_proof(&object, &proof).unwrap();
    assert!(read().unwrap() == Some(proof));
    let max = i64::try_from(evolite_gov::MAX_MONEY).unwrap();
    for bad in [i64::MIN, -1, 0, max + 1, i64::MAX] {
        db.db.execute("UPDATE proofs SET amount=?1", [bad]).unwrap();
        assert!(matches!(read(), Err(StoreError::Invalid)));
    }
}

#[test]
fn collateral_variants_do_not_poison_proof_before_or_after_verification() {
    let dir = Sandbox::new();
    let db = dir.open();
    let a = candidate(1);
    let b = candidate(2);
    assert!(a.hash() == b.hash());
    db.save_object(&a, END, 500).unwrap();
    db.save_object(&b, END, 501).unwrap();
    assert_eq!(db.objects().unwrap().len(), 2);
    let proof = ProofRecord {
        object_hash: b.hash(),
        txid: b.collateral_hash,
        block_hash: [9; 32],
        height: 100,
        vout: 0,
        amount: 100_000_000,
        checked_anchor: [3; 32],
        checked_at: 600,
    };
    db.set_tip(104, proof.checked_anchor).unwrap();
    assert_eq!(db.save_proof(&b, &proof), Err(StoreError::Conflict));
    db.set_tip(105, proof.checked_anchor).unwrap();
    assert_eq!(db.save_proof(&a, &proof), Err(StoreError::Invalid));
    db.save_proof(&b, &proof).unwrap();
    db.save_object(&a, END, 601).unwrap();
    assert!(db.objects().unwrap() == [b.clone()]);
    assert!(db.proof(a.hash(), [3; 32]).unwrap() == Some(proof));
    assert!(db.proof(a.hash(), [4; 32]).unwrap().is_none());
    db.set_tip(105, [4; 32]).unwrap();
    assert!(db.proof(a.hash(), [3; 32]).unwrap().is_none());
    assert_eq!(db.objects().unwrap().len(), 2);
    db.db.execute("UPDATE objects SET raw=x'01'", []).unwrap();
    assert!(matches!(db.objects(), Err(StoreError::Invalid)));
}

#[test]
fn outpoint_claims_and_offline_metadata_are_tied_to_one_tip() {
    let dir = Sandbox::new();
    let db = dir.open();
    let entry = OutpointRecord {
        outpoint: vote([1; 32], 800, VoteOutcome::Yes).outpoint,
        pro_tx_hash: [2; 32],
        voting_key_id: [3; 20],
        operator_key: [4; 48],
        is_evonode: true,
        active: false,
        checked_height: 27,
    };
    db.set_tip(27, [1; 32]).unwrap();
    db.replace_outpoints([1; 32], &[entry]).unwrap();
    assert!(db.replace_outpoints([1; 32], &[entry, entry]).is_err());
    assert!(db.outpoints([1; 32]).unwrap() == [entry]);
    db.finish_sync([1; 32], 900).unwrap();
    db.set_tip(27, [2; 32]).unwrap();
    assert!(db.outpoints([1; 32]).unwrap().is_empty());
    assert!(db.outpoints([2; 32]).unwrap().is_empty());
    assert!(db.last_sync().unwrap().is_none());
    assert_eq!(db.finish_sync([1; 32], 901), Err(StoreError::Conflict));
}

#[test]
fn latest_verified_vote_wins_with_core_tie_break_and_key_rotation() {
    let dir = Sandbox::new();
    let db = dir.open();
    let proposal = candidate(1);
    db.save_object(&proposal, END, 500).unwrap();
    let hash = proposal.hash();
    let yes = vote(hash, 700, VoteOutcome::Yes);
    let no = vote(hash, 700, VoteOutcome::No);
    let mut invalid = yes.clone();
    invalid.signature[0] ^= 1;
    assert!(!db.save_vote(&invalid, VoteState::WrongKey, 700).unwrap());
    assert!(db.save_vote(&yes, VoteState::Verified, 700).unwrap());
    assert!(!db.save_vote(&invalid, VoteState::WrongKey, 701).unwrap());
    assert!(!db.is_rejected(digest(&yes.encode().unwrap())).unwrap());
    assert!(db.save_vote(&no, VoteState::Verified, 701).unwrap());
    assert!(!db.save_vote(&yes, VoteState::Verified, 702).unwrap());
    let future = vote(hash, 710, VoteOutcome::Abstain);
    assert!(
        !db.save_vote(&future, VoteState::UnresolvedOutpoint, 710)
            .unwrap()
    );
    assert!(!db.save_vote(&no, VoteState::Verified, 720).unwrap());
    let stored = db.votes(hash).unwrap();
    assert_eq!(stored.len(), 1);
    assert!(stored[0].vote == no);
    let received_at: i64 = db
        .db
        .query_row("SELECT received_at FROM votes", [], |row| row.get(0))
        .unwrap();
    assert_eq!(received_at, 701);
    db.reclassify_vote(&no, VoteState::WrongKey).unwrap();
    let mut rotated = no.clone();
    rotated.signature[0] ^= 1;
    assert!(db.save_vote(&rotated, VoteState::Verified, 720).unwrap());
    assert_eq!(
        db.reclassify_vote(&no, VoteState::Stale),
        Err(StoreError::Conflict)
    );
    assert!(db.votes(hash).unwrap()[0].vote == rotated);
    db.prune(END).unwrap();
    assert!(db.votes(hash).unwrap().is_empty());
}

#[test]
fn funding_none_is_a_current_network_vote_but_never_an_outgoing_choice() {
    let dir = Sandbox::new();
    let db = dir.open();
    let object = candidate(1);
    db.save_object(&object, END, 500).unwrap();
    let hash = object.hash();
    for (i, outcome) in [VoteOutcome::Yes, VoteOutcome::No, VoteOutcome::Abstain]
        .into_iter()
        .enumerate()
    {
        let time = 600 + i64::try_from(i).unwrap() * 10;
        let original = vote(hash, time, outcome);
        assert!(db.save_vote(&original, VoteState::Verified, time).unwrap());
        for earlier in [time - 1, time] {
            let none = vote(hash, earlier, VoteOutcome::None);
            assert!(!db.save_vote(&none, VoteState::Verified, time).unwrap());
            assert!(db.votes(hash).unwrap()[0].vote == original);
        }
        let none = vote(hash, time + 1, VoteOutcome::None);
        assert!(db.save_vote(&none, VoteState::Verified, time + 1).unwrap());
        let rows = dir.open().votes(hash).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].state, VoteState::Verified);
        assert_eq!(rows[0].vote.outcome, VoteOutcome::None);
        assert_eq!(
            db.record_own_votes("a", &[none], time + 1, &[[1; 32], [2; 32], [3; 32]]),
            Err(StoreError::Invalid)
        );
        assert!(!db.has_pending_votes("a").unwrap());
    }
}

#[test]
fn pending_vote_batch_is_atomic_and_requires_an_independent_exact_echo_after_restart() {
    let dir = Sandbox::new();
    let db = dir.open();
    let proposal = candidate(2);
    let hash = proposal.hash();
    db.save_object(&proposal, END, 500).unwrap();
    let original = vote(hash, 550, VoteOutcome::Yes);
    db.save_vote(&original, VoteState::Verified, 550).unwrap();
    let changed = vote(hash, 4200, VoteOutcome::No);
    let tags = [[1; 32], [2; 32], [3; 32]];
    let batch = std::slice::from_ref(&changed);
    assert_eq!(
        db.record_own_votes("a", &[changed.clone(), changed.clone()], 4200, &tags),
        Err(StoreError::Cooldown)
    );
    assert!(db.own_votes("a", hash).unwrap().is_empty());
    db.record_own_votes("a", batch, 4200, &tags).unwrap();
    db.update_delivery(changed.vote_hash(), 3, 0).unwrap();
    drop(db);
    let db = dir.open();
    assert!(db.own_votes("b", hash).unwrap().is_empty());
    assert!(db.has_pending_votes("a").unwrap());
    assert!(!db.has_pending_votes("b").unwrap());
    assert_eq!(db.last_sent(hash, changed.outpoint).unwrap(), Some(4200));
    assert_eq!(
        db.record_own_votes("b", batch, 7799, &tags),
        Err(StoreError::Cooldown)
    );
    assert_eq!(
        db.record_own_votes("a", batch, 7799, &tags),
        Err(StoreError::Cooldown)
    );
    assert!(!db.save_vote(&changed, VoteState::Verified, 4210).unwrap());
    assert!(db.votes(hash).unwrap()[0].vote == original);
    db.update_delivery(changed.vote_hash(), 3, 1).unwrap();
    db.update_delivery(changed.vote_hash(), 3, 1).unwrap();
    let mut forged = changed.clone();
    forged.signature[1] ^= 1;
    assert!(!db.save_vote(&forged, VoteState::Verified, 4220).unwrap());
    assert!(db.save_vote(&changed, VoteState::Verified, 4220).unwrap());
    let pending = db.own_votes("a", hash).unwrap();
    assert!(pending[0].observed);
    assert!(!db.has_pending_votes("a").unwrap());
    assert_eq!(pending[0].confirmed, 1);
    assert!(pending[0].announced == tags);
    assert!(db.votes(hash).unwrap()[0].vote == changed);
    let pending = vote(hash, 7800, VoteOutcome::Yes);
    db.record_own_votes("a", std::slice::from_ref(&pending), 7800, &tags)
        .unwrap();
    let next = vote(hash, 11400, VoteOutcome::Abstain);
    db.record_own_votes("a", std::slice::from_ref(&next), 11400, &tags)
        .unwrap();
    assert_eq!(db.own_votes("a", hash).unwrap().len(), 1);
    assert!(!db.save_vote(&pending, VoteState::Verified, 11401).unwrap());
    assert!(db.votes(hash).unwrap()[0].vote == changed);
    db.update_delivery(next.vote_hash(), 3, 1).unwrap();
    assert!(db.save_vote(&next, VoteState::Verified, 11402).unwrap());
    assert!(!dir.open().has_pending_votes("a").unwrap());
}

#[test]
fn duplicate_orphans_do_not_extend_the_ttl() {
    let dir = Sandbox::new();
    let db = dir.open();
    let vote = vote([3; 32], 700, VoteOutcome::Yes);
    db.stash_orphan(&vote, 700).unwrap();
    db.stash_orphan(&vote, 1200).unwrap();
    assert_eq!(db.orphans(vote.parent_hash, 1299).unwrap().len(), 1);
    assert!(db.orphans(vote.parent_hash, 1300).unwrap().is_empty());
}

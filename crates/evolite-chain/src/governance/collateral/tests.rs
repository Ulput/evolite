use super::source::Placement;
use super::*;
use crate::governance::proposal_fee::ConflictHint;
use crate::governance::store::tests::{Sandbox, candidate};
use dash_spv::types::HashedBlockHeader;
use dashcore::consensus::Encodable;
use dashcore::{ScriptBuf, Txid, constants::genesis_block};
use evolite_gov::COIN;
use std::sync::atomic::{AtomicUsize, Ordering};

struct Synthetic {
    tip: Tip,
    blocks: Vec<Block>,
    requests: AtomicUsize,
    echoes: AtomicUsize,
    replace_tip: bool,
    delay: bool,
    forged_placement: bool,
    empty: bool,
}

impl Source for Synthetic {
    async fn current(&self) -> Option<Tip> {
        let mut tip = self.tip;
        if self.replace_tip && self.requests.load(Ordering::Relaxed) != 0 {
            tip.hash[0] ^= 1;
        }
        Some(tip)
    }

    async fn placement(&self, _: Txid) -> Option<Placement> {
        if self.empty {
            return None;
        }
        let block = &self.blocks[1];
        Some(Placement {
            transaction: block.txdata[0].clone(),
            height: if self.forged_placement { 4 } else { 1 },
            block_hash: Some(block.block_hash()),
        })
    }

    async fn block(&self, hash: BlockHash) -> Option<Block> {
        self.requests.fetch_add(1, Ordering::Relaxed);
        if self.empty {
            return None;
        }
        if self.delay {
            std::future::pending::<()>().await;
        }
        let mut block = self
            .blocks
            .iter()
            .find(|block| block.block_hash() == hash)?
            .clone();
        if self.forged_placement {
            block.txdata[0].output[0].value ^= 1;
        }
        Some(block)
    }

    async fn peer_block(
        &self,
        _: Network,
        verified: &[SocketAddr],
        hash: BlockHash,
    ) -> Option<Block> {
        assert_eq!(verified.len(), 1);
        self.echoes.fetch_add(1, Ordering::Relaxed);
        if self.empty {
            return None;
        }
        self.blocks
            .iter()
            .find(|block| block.block_hash() == hash)
            .cloned()
    }
}

fn fixture(dir: &Sandbox) -> (Verifier, Synthetic, GovernanceObject) {
    let mut verifier = Verifier::new(dir.path());
    let mut object = candidate(1);
    let mut blocks = Vec::new();
    let mut bytes = vec![];
    let mut parent = BlockHash::all_zeros();
    for height in 0..=6 {
        let mut block = genesis_block(Network::Regtest);
        block.header.time = 1_000 + height;
        block.header.prev_blockhash = parent;
        if height == 1 {
            let tx = &mut block.txdata[0];
            tx.input[0].previous_output =
                dashcore::OutPoint::new(Txid::from_byte_array([3; 32]), 2);
            let mut script = vec![0x6a, 32];
            script.extend_from_slice(&object.hash());
            tx.output[0].script_pubkey = ScriptBuf::from_bytes(script);
            tx.output[0].value = COIN;
            object.collateral_hash = tx.txid().to_byte_array();
        }
        block.header.merkle_root = block.compute_merkle_root().expect("single transaction");
        block.header.nonce = (0..1_000)
            .find(|nonce| {
                let mut header = block.header;
                header.nonce = *nonce;
                header.target().is_met_by(header.block_hash())
            })
            .expect("synthetic regtest work");
        parent = block.block_hash();
        HashedBlockHeader::from(block.header)
            .consensus_encode(&mut bytes)
            .expect("record");
        blocks.push(block);
    }
    std::fs::create_dir_all(&verifier.directory).expect("isolated headers");
    std::fs::write(verifier.directory.join("segment_000000.dat"), bytes)
        .expect("synthetic headers");
    verifier.history.synthetic_limit = Some(blocks[0].header.target());
    let source = Synthetic {
        tip: Tip {
            height: 6,
            hash: parent.to_byte_array(),
            time: 1_006,
        },
        blocks,
        requests: AtomicUsize::new(0),
        echoes: AtomicUsize::new(0),
        replace_tip: false,
        delay: false,
        forged_placement: false,
        empty: false,
    };
    verifier.set_peers(source.tip, &[SocketAddr::from(([127, 0, 0, 1], 1))]);
    (verifier, source, object)
}

#[tokio::test]
async fn conflict_requires_an_independent_transaction_spending_the_exact_reserved_input() {
    let dir = Sandbox::new();
    let (mut verifier, mut source, _) = fixture(&dir);
    let block = &source.blocks[1];
    let tx = &block.txdata[0];
    let hint = ConflictHint {
        height: 1,
        block_hash: block.block_hash(),
        txid: tx.txid(),
    };
    let fee = Txid::from_byte_array([4; 32]);
    let inputs = [tx.input[0].previous_output];
    let mut unrelated = inputs;
    unrelated[0].vout += 1;
    source.forged_placement = true;
    assert!(
        verifier
            .conflict_at(&source, source.tip, hint, fee, &inputs)
            .await
            .is_none()
    );
    assert_eq!(source.echoes.load(Ordering::Relaxed), 0);
    source.forged_placement = false;
    assert!(
        verifier
            .conflict_at(&source, source.tip, hint, fee, &inputs)
            .await
            .is_some()
    );
    assert!(
        verifier
            .conflict_at(&source, source.tip, hint, hint.txid, &inputs)
            .await
            .is_none()
    );
    assert!(
        verifier
            .conflict_at(&source, source.tip, hint, fee, &unrelated)
            .await
            .is_none()
    );
    for changed in [
        ConflictHint { height: 2, ..hint },
        ConflictHint { height: 7, ..hint },
        ConflictHint {
            block_hash: BlockHash::all_zeros(),
            ..hint
        },
        ConflictHint {
            txid: Txid::all_zeros(),
            ..hint
        },
    ] {
        assert!(
            verifier
                .conflict_at(&source, source.tip, changed, fee, &inputs)
                .await
                .is_none()
        );
    }
    assert_eq!(source.requests.load(Ordering::Relaxed), 2);
}

#[tokio::test]
async fn a_fork_during_the_competing_block_read_cannot_release_inputs() {
    let dir = Sandbox::new();
    let (mut verifier, mut source, _) = fixture(&dir);
    let block = &source.blocks[1];
    let tx = &block.txdata[0];
    let hint = ConflictHint {
        height: 1,
        block_hash: block.block_hash(),
        txid: tx.txid(),
    };
    let inputs = [tx.input[0].previous_output];
    source.replace_tip = true;
    let fee = Txid::from_byte_array([8; 32]);
    assert!(
        verifier
            .conflict_at(&source, source.tip, hint, fee, &inputs)
            .await
            .is_none()
    );
    assert_eq!(source.requests.load(Ordering::Relaxed), 1);
    assert_eq!(source.echoes.load(Ordering::Relaxed), 0);
}

#[tokio::test]
async fn read_only_recovery_has_no_session_even_after_foreground_peers_are_known() {
    let dir = Sandbox::new();
    let (mut verifier, source, object) = fixture(&dir);
    let chain = Chain::default();
    let local = Live::new(&chain, None);
    assert!(!verifier.peers.is_empty());
    assert!(
        local
            .peer_block(Network::Testnet, &verifier.peers, BlockHash::all_zeros())
            .await
            .is_none()
    );
    assert!(
        verifier
            .verify_local_or_dapi(&chain, &object, 1_000, source.tip)
            .await
            == Proof::Unavailable
    );
}

#[tokio::test]
async fn stale_peers_dont_supply_a_block_after_a_same_height_fork() {
    let dir = Sandbox::new();
    let (mut verifier, mut source, object) = fixture(&dir);
    source.forged_placement = true;
    let mut previous = source.tip;
    previous.hash[0] ^= 1;
    verifier.set_peers(previous, &[SocketAddr::from(([127, 0, 0, 1], 1))]);
    assert!(
        verifier
            .verify_inner(&source, &object, 1_000, source.tip)
            .await
            == Proof::Unavailable
    );
    assert_eq!(source.echoes.load(Ordering::Relaxed), 0);
    verifier.set_peers(source.tip, &[SocketAddr::from(([127, 0, 0, 1], 1))]);
    assert!(matches!(
        verifier
            .verify_inner(&source, &object, 1_000, source.tip)
            .await,
        Proof::Verified(_)
    ));
}

#[tokio::test]
async fn forged_placement_and_merkle_root_require_independent_fallback_and_recheck() {
    let dir = Sandbox::new();
    let (mut verifier, mut source, object) = fixture(&dir);
    source.forged_placement = true;
    let proof = verifier
        .verify_inner(&source, &object, 1_000, source.tip)
        .await;
    assert!(matches!(
        proof,
        Proof::Verified(Evidence {
            height: 1,
            confirmations: 6,
            ..
        })
    ));
    assert!(source.echoes.load(Ordering::Relaxed) > 0);
    let requests = source.requests.load(Ordering::Relaxed);
    assert!(
        verifier
            .verify_inner(&source, &object, 1_000, source.tip)
            .await
            == proof
    );
    assert_eq!(source.requests.load(Ordering::Relaxed), requests);
    std::fs::remove_file(verifier.directory.join("segment_000000.dat")).expect("remove segment");
    assert!(
        verifier
            .verify_inner(&source, &object, 1_000, source.tip)
            .await
            == Proof::Unavailable
    );
}

#[tokio::test]
async fn changed_live_lock_during_fetch_prevents_confirmation() {
    let dir = Sandbox::new();
    let (mut verifier, mut source, object) = fixture(&dir);
    source.replace_tip = true;
    assert!(
        verifier
            .verify_inner(&source, &object, 1_000, source.tip)
            .await
            == Proof::Unavailable
    );
    assert_eq!(source.requests.load(Ordering::Relaxed), 1);
    assert!(verifier.known.is_empty());
    assert!(
        verifier
            .verify_inner(&source, &object, 1_000, source.tip)
            .await
            == Proof::Unavailable
    );
    assert_eq!(source.requests.load(Ordering::Relaxed), 1);
}

#[tokio::test]
async fn unverified_or_missing_placement_cannot_poison_a_later_valid_fee() {
    let dir = Sandbox::new();
    let (mut verifier, source, object) = fixture(&dir);
    let mut other = object.clone();
    other.collateral_hash[0] ^= 1;
    assert!(object.hash() == other.hash());
    for _ in 0..2 {
        assert!(
            verifier
                .verify_inner(&source, &other, 1_000, source.tip)
                .await
                == Proof::NotLocated
        );
        assert!(matches!(
            verifier
                .verify_inner(&source, &object, 1_000, source.tip)
                .await,
            Proof::Verified(_)
        ));
    }
}

#[tokio::test]
async fn an_empty_source_is_unavailable_and_not_a_missing_deposit() {
    let dir = Sandbox::new();
    let (mut verifier, mut source, object) = fixture(&dir);
    source.empty = true;
    assert!(
        verifier
            .verify_inner(&source, &object, 1_000, source.tip)
            .await
            == Proof::Unavailable
    );
}

#[tokio::test]
async fn incomplete_header_walk_without_candidates_is_unavailable_not_not_located() {
    use dashcore::block::Header;

    let dir = Sandbox::new();
    let mut verifier = Verifier::new(dir.path());
    let genesis = genesis_block(Network::Regtest).header;
    let limit = genesis.target();
    let mine = |mut header: Header| -> Header {
        let nonce = (0..1_000)
            .find(|nonce| {
                let mut candidate = header;
                candidate.nonce = *nonce;
                candidate.target().is_met_by(candidate.block_hash())
            })
            .expect("synthetic regtest work");
        header.nonce = nonce;
        header
    };
    let mut anchor_header = genesis;
    anchor_header.time = 500_000;
    anchor_header.prev_blockhash = BlockHash::all_zeros();
    let anchor_header = mine(anchor_header);
    let mut tip_header = anchor_header;
    tip_header.time = 1_006;
    tip_header.prev_blockhash = anchor_header.block_hash();
    let tip_header = mine(tip_header);
    let mut bytes = Vec::new();
    HashedBlockHeader::from(anchor_header)
        .consensus_encode(&mut bytes)
        .expect("anchor record");
    HashedBlockHeader::from(tip_header)
        .consensus_encode(&mut bytes)
        .expect("tip record");
    std::fs::create_dir_all(&verifier.directory).expect("isolated headers");
    std::fs::write(verifier.directory.join("segment_000001.dat"), bytes)
        .expect("synthetic headers");
    verifier.history.synthetic_limit = Some(limit);
    verifier.history.synthetic_checkpoints = vec![Anchor {
        height: 10_000,
        hash: anchor_header.block_hash(),
        time: 500_000,
    }];
    let tip = Tip {
        height: 10_001,
        hash: tip_header.block_hash().to_byte_array(),
        time: 1_006,
    };
    let source = Synthetic {
        tip,
        blocks: vec![],
        requests: AtomicUsize::new(0),
        echoes: AtomicUsize::new(0),
        replace_tip: false,
        delay: false,
        forged_placement: false,
        empty: true,
    };
    let object = candidate(1);
    assert!(verifier.verify_inner(&source, &object, 1_000, tip).await == Proof::Unavailable);
    assert_eq!(source.requests.load(Ordering::Relaxed), 0);

    let control_dir = Sandbox::new();
    let (mut control, control_source, control_object) = fixture(&control_dir);
    let mut absent = control_object;
    absent.collateral_hash[0] ^= 1;
    assert!(
        control
            .verify_inner(&control_source, &absent, 1_000, control_source.tip)
            .await
            == Proof::NotLocated
    );
}

#[tokio::test(start_paused = true)]
async fn timeout_is_charged_and_exhausted_limits_do_not_start_another_request() {
    let dir = Sandbox::new();
    let (mut verifier, mut source, object) = fixture(&dir);
    source.delay = true;
    let mut attempt = Attempt {
        source: &source,
        target: Target::from(&object),
        rules: params(Network::Testnet).expect("rules"),
        tip: source.tip,
        bytes: MAX_BLOCK,
        blocks: 800,
        missed: false,
    };
    let anchor = Anchor::from_tip(source.tip);
    assert!(verifier.fetch(&mut attempt, anchor).await.is_none());
    assert_eq!((attempt.bytes, attempt.blocks), (0, 799));
    assert!(verifier.fetch(&mut attempt, anchor).await.is_none());
    attempt.bytes = 64 * MIB;
    attempt.blocks = 0;
    assert!(verifier.fetch(&mut attempt, anchor).await.is_none());
    assert_eq!(source.requests.load(Ordering::Relaxed), 1);
    assert_eq!(source.echoes.load(Ordering::Relaxed), 0);
}

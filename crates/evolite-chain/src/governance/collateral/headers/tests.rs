use super::*;
use dashcore::consensus::Encodable;
use dashcore::{Network, constants::genesis_block};
use std::fs;
use std::sync::atomic::{AtomicU64, Ordering};

struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        static ID: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "evolite-headers-{}-{}",
            std::process::id(),
            ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).expect("isolated test directory");
        Self(path)
    }

    fn write(&self, height: u32, bytes: &[u8]) {
        fs::write(file_path(&self.0, height), bytes).expect("synthetic segment");
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn encode(header: Header) -> Vec<u8> {
    let mut bytes = vec![];
    HashedBlockHeader::from(header)
        .consensus_encode(&mut bytes)
        .expect("record");
    assert_eq!(bytes.len(), WIDTH);
    bytes
}

fn next(parent: Header) -> Header {
    let mut child = parent;
    child.time += 1;
    child.prev_blockhash = parent.block_hash();
    for nonce in 0..1_000 {
        child.nonce = nonce;
        if child.target().is_met_by(child.block_hash()) {
            return child;
        }
    }
    panic!("no synthetic regtest header");
}

fn next_step(parent: Header, step: u32) -> Header {
    let mut child = parent;
    child.time = child.time.wrapping_add(step);
    child.prev_blockhash = parent.block_hash();
    for nonce in 0..1_000 {
        child.nonce = nonce;
        if child.target().is_met_by(child.block_hash()) {
            return child;
        }
    }
    panic!("no synthetic regtest header");
}

fn as_tip(header: Header, height: u32) -> Tip {
    Tip {
        height,
        hash: header.block_hash().to_byte_array(),
        time: i64::from(header.time),
    }
}

#[test]
fn segment_boundary_and_partial_last_segment_follow_the_live_branch() {
    let folder = Folder::new();
    let parent = genesis_block(Network::Regtest).header;
    let child = next(parent);
    let mut bytes = vec![0; (RECORDS as usize - 1) * WIDTH];
    bytes.extend_from_slice(&encode(parent));
    folder.write(9_999, &bytes);
    folder.write(10_000, &encode(child));
    assert!(folder.0.join("segment_000000.dat").exists());
    assert!(folder.0.join("segment_000001.dat").exists());
    let tip = as_tip(child, 10_000);
    let mut history = History::default();
    let target = Request::Height(9_999);
    let found = history
        .walk(&folder.0, tip, target, child.target())
        .expect("linked segments");
    assert!(found.complete);
    assert_eq!(found.anchors.len(), 1);
    assert_eq!(found.anchors[0].hash, parent.block_hash());
    assert_eq!(found.anchors[0].height, 9_999);
    assert!(
        history
            .walk(&folder.0, tip, Request::Height(10_001), child.target())
            .is_none()
    );
    assert!(read_range(&folder.0, 9_999, 10_000).is_none());
    // Known links from the previous branch cannot carry across a same-height fork.
    let fork = next(child);
    folder.write(10_000, &encode(fork));
    assert!(
        history
            .walk(&folder.0, tip, target, child.target())
            .is_none()
    );
    assert!(
        history
            .walk(&folder.0, as_tip(fork, 10_000), target, child.target())
            .is_none()
    );
    bytes[(RECORDS as usize - 1) * WIDTH..].copy_from_slice(&encode(child));
    folder.write(9_999, &bytes);
    assert!(
        history
            .walk(&folder.0, as_tip(fork, 10_000), target, child.target())
            .is_some()
    );
}

#[test]
fn strict_length_and_open_errors_do_not_create_or_repair_segments() {
    let folder = Folder::new();
    let path = file_path(&folder.0, 0);
    assert!(read_range(&folder.0, 0, 0).is_none());
    assert!(!path.exists());
    fs::create_dir(&path).expect("not a file");
    assert!(read_range(&folder.0, 0, 0).is_none());
    fs::remove_dir(&path).expect("remove empty test directory");
    let bytes = encode(genesis_block(Network::Testnet).header);
    fs::write(path.with_extension("tmp"), &bytes).expect("temporary sibling");
    assert!(read_range(&folder.0, 0, 0).is_none());
    folder.write(0, &[bytes.as_slice(), &[1]].concat());
    assert!(read_range(&folder.0, 0, 0).is_none());
    assert_eq!(fs::metadata(&path).expect("metadata").len(), 113);
    folder.write(0, &vec![0; MAX_FILE as usize + WIDTH]);
    assert!(read_range(&folder.0, 0, 0).is_none());
    folder.write(0, &bytes);
    assert_eq!(read_range(&folder.0, 0, 0).expect("complete record"), bytes);
}

#[test]
fn never_trust_a_cached_hash_or_unchecked_work() {
    let real = genesis_block(Network::Testnet).header;
    let hash = real.block_hash();
    let mut bytes = encode(real);
    assert!(decode(&bytes, hash, pow_limit()).is_some());
    bytes[WIDTH - 1] ^= 1;
    assert!(decode(&bytes, hash, pow_limit()).is_none());
    bytes[WIDTH - 1] ^= 1;
    bytes[0] ^= 1;
    assert!(decode(&bytes, hash, pow_limit()).is_none());
    let mut header = real;
    header.bits = CompactTarget::from_consensus(0x0300_8000);
    assert!(decode(&encode(header), header.block_hash(), pow_limit()).is_none());
    let easy = genesis_block(Network::Regtest).header;
    assert!(decode(&encode(easy), easy.block_hash(), pow_limit()).is_none());
    assert!(decode(&encode(real), BlockHash::all_zeros(), pow_limit()).is_none());
}

#[test]
fn exact_sentinel_is_never_an_anchor() {
    let mut bytes = [0xff; 80];
    bytes[..4].copy_from_slice(&i32::MAX.to_le_bytes());
    let header: Header = dashcore::consensus::deserialize(&bytes).expect("sentinel");
    assert!(sentinel(&header));
    assert!(decode(&encode(header), header.block_hash(), pow_limit()).is_none());
    let mut other = header;
    other.nonce -= 1;
    assert!(!sentinel(&other));
}

#[test]
fn rechecking_after_atomic_replacement_and_removal_rejects_stale_headers() {
    let folder = Folder::new();
    let first = genesis_block(Network::Testnet).header;
    let anchor = Anchor::from_tip(as_tip(first, 0));
    let path = file_path(&folder.0, 0);
    folder.write(0, &encode(first));
    assert!(checked(&folder.0, anchor, pow_limit()));
    let temp = path.with_extension("tmp");
    fs::write(&temp, encode(genesis_block(Network::Mainnet).header)).expect("replacement");
    let next_path = path.clone();
    std::thread::scope(|scope| {
        let writer = scope.spawn(move || fs::rename(temp, next_path).expect("atomic replace"));
        if let Some(record) = read_range(&folder.0, 0, 0)
            && let Some(decoded) = decode(&record, anchor.hash, pow_limit())
        {
            assert_eq!(decoded, first);
        }
        writer.join().expect("writer");
    });
    assert!(!checked(&folder.0, anchor, pow_limit()));
    fs::remove_file(path).expect("remove synthetic segment");
    assert!(!checked(&folder.0, anchor, pow_limit()));
}

#[test]
fn deep_height_walk_reaches_past_the_old_8192_header_limit() {
    let folder = Folder::new();
    let genesis = genesis_block(Network::Regtest).header;
    let limit = genesis.target();
    let mut header = genesis;
    let mut bytes = Vec::new();
    for height in 0..=8_200u32 {
        if height > 0 {
            header = next(header);
        }
        bytes.extend_from_slice(&encode(header));
    }
    folder.write(0, &bytes);
    let tip = as_tip(header, 8_200);
    let mut history = History {
        synthetic_limit: Some(limit),
        ..History::default()
    };
    let found = history
        .walk(&folder.0, tip, Request::Height(1), limit)
        .expect("deep height");
    assert!(found.complete);
    assert_eq!(found.anchors.len(), 1);
    assert_eq!(found.anchors[0].height, 1);
}

#[test]
fn checkpoint_anchor_reaches_past_a_damaged_tip_tail_and_old_window() {
    let folder = Folder::new();
    let genesis = genesis_block(Network::Regtest).header;
    let limit = genesis.target();
    let mut header = genesis;
    let mut records = Vec::new();
    let mut hashes = vec![header.block_hash()];
    let mut times = vec![i64::from(header.time)];
    for _ in 0..1_200u32 {
        header = next(header);
        records.push(encode(header));
        hashes.push(header.block_hash());
        times.push(i64::from(header.time));
    }
    records.insert(0, encode(genesis));
    let mut bytes: Vec<u8> = records.concat();
    bytes[1_000 * WIDTH] ^= 1;
    folder.write(0, &bytes);
    let tip = as_tip(header, 1_200);
    let checkpoint = Anchor {
        height: 900,
        hash: hashes[900],
        time: times[900],
    };

    let mut tip_only = History {
        synthetic_limit: Some(limit),
        ..History::default()
    };
    assert!(
        tip_only
            .walk(&folder.0, tip, Request::Height(500), limit)
            .is_none()
    );

    let mut history = History {
        synthetic_limit: Some(limit),
        synthetic_checkpoints: vec![checkpoint],
        ..History::default()
    };
    let found = history
        .walk(&folder.0, tip, Request::Height(500), limit)
        .expect("checkpoint height");
    assert!(found.complete);
    assert_eq!(found.anchors[0].height, 500);
    assert_eq!(found.anchors[0].hash, hashes[500]);
    let window = history
        .walk(
            &folder.0,
            tip,
            Request::Windows {
                intervals: [
                    (times[500], times[600]),
                    (times[600], times[700]),
                    (times[700], times[800]),
                ],
                turn: 0,
            },
            limit,
        )
        .expect("checkpoint window");
    assert!(window.complete);
    assert!(window.anchors.iter().any(|anchor| anchor.height == 500));
}

#[test]
fn closest_eligible_checkpoint_wins_independently_of_remembered_anchors_and_tip_changes() {
    let mut history = History::default();
    history
        .canonical
        .insert(1_500_000, BlockHash::from_byte_array([7; 32]));
    let tip = Tip {
        height: 1_600_000,
        hash: [8; 32],
        time: 1_600_000,
    };
    let checkpoints = history.checkpoints(tip.height);
    let (height, _, canonical) = history
        .start_height(1_258_470, tip, &checkpoints)
        .expect("checkpoint above target");
    assert_eq!(height, 1_300_000);
    assert!(canonical);

    let tip = Tip {
        height: 1_613_630,
        hash: [9; 32],
        time: 1_613_630,
    };
    let checkpoints = history.checkpoints(tip.height);
    let (height, _, canonical) = history
        .start_height(1_549_000, tip, &checkpoints)
        .expect("nearby checkpoint");
    assert_eq!(height, 1_550_000);
    assert!(canonical);

    let tip = Tip {
        height: 1_549_744,
        hash: [10; 32],
        time: 1_549_744,
    };
    let checkpoints = history.checkpoints(tip.height);
    let (height, hash, canonical) = history
        .start_height(1_549_000, tip, &checkpoints)
        .expect("live tip fallback");
    assert_eq!(height, 1_549_744);
    assert_eq!(hash, BlockHash::from_byte_array([10; 32]));
    assert!(!canonical);
}

#[test]
fn windows_start_above_each_interval_and_cover_later_deposits_and_fresh_heights() {
    let folder = Folder::new();
    let genesis = genesis_block(Network::Regtest).header;
    let limit = genesis.target();
    let mut header = genesis;
    let mut records = vec![encode(genesis)];
    let mut hashes = vec![genesis.block_hash()];
    let mut times = vec![i64::from(genesis.time)];
    for _ in 0..1_200u32 {
        header = next_step(header, 360);
        records.push(encode(header));
        hashes.push(header.block_hash());
        times.push(i64::from(header.time));
    }
    folder.write(0, &records.concat());
    let tip = as_tip(header, 1_200);
    let mut history = History {
        synthetic_limit: Some(limit),
        synthetic_checkpoints: vec![
            Anchor {
                height: 930,
                hash: hashes[930],
                time: times[930],
            },
            Anchor {
                height: 1_200,
                hash: hashes[1_200],
                time: times[1_200],
            },
        ],
        ..History::default()
    };
    let object_time = times[950];
    let found = history
        .walk(
            &folder.0,
            tip,
            Request::Windows {
                intervals: [
                    (object_time - 2 * 3_600, object_time + 24 * 3_600),
                    (times[1_100], times[1_200]),
                    (times[1_100], times[1_200]),
                ],
                turn: 0,
            },
            limit,
        )
        .expect("window walk");
    assert!(found.complete);
    assert!(found.anchors.iter().any(|anchor| anchor.height == 950));
    assert!(found.anchors.iter().any(|anchor| anchor.height == 1_150));
}

#[test]
fn windows_rotate_between_retries_so_a_starved_checkpoint_is_reached() {
    let folder = Folder::new();
    let genesis = genesis_block(Network::Regtest).header;
    let limit = genesis.target();
    let mut header = genesis;
    let mut records = vec![encode(genesis)];
    let mut hashes = vec![genesis.block_hash()];
    let mut times = vec![i64::from(genesis.time)];
    for _ in 0..2_500u32 {
        header = next_step(header, 150);
        records.push(encode(header));
        hashes.push(header.block_hash());
        times.push(i64::from(header.time));
    }
    folder.write(0, &records.concat());
    let tip = as_tip(header, 2_500);
    let mut history = History {
        synthetic_limit: Some(limit),
        synthetic_batches: Some(2),
        synthetic_checkpoints: vec![
            Anchor {
                height: 1_000,
                hash: hashes[1_000],
                time: times[1_000],
            },
            Anchor {
                height: 2_000,
                hash: hashes[2_000],
                time: times[2_000],
            },
        ],
        ..History::default()
    };
    let intervals = [
        (times[100], times[1_000]),
        (times[1_600], times[1_700]),
        (times[1_600], times[1_700]),
    ];
    let first = history
        .walk(
            &folder.0,
            tip,
            Request::Windows { intervals, turn: 0 },
            limit,
        )
        .expect("first incomplete window walk");
    assert!(!first.complete);
    assert!(
        !first.anchors.iter().any(|anchor| anchor.height == 2_000),
        "the second window must be starved by the shared budget"
    );
    let retried = history
        .walk(
            &folder.0,
            tip,
            Request::Windows { intervals, turn: 1 },
            limit,
        )
        .expect("retried window walk");
    assert!(!retried.complete);
    assert!(
        retried.anchors.iter().any(|anchor| anchor.height == 2_000)
            && retried.anchors.iter().any(|anchor| anchor.height == 1_600),
        "the next turn rotates to the missed window"
    );
}

#[test]
fn walk_reports_incomplete_when_the_next_segment_is_missing() {
    let folder = Folder::new();
    let genesis = genesis_block(Network::Regtest).header;
    let child = next(genesis);
    folder.write(10_000, &encode(child));
    let tip = as_tip(child, 10_000);
    let mut history = History::default();
    let found = history
        .walk(
            &folder.0,
            tip,
            Request::Windows {
                intervals: [
                    (0, i64::from(child.time)),
                    (0, i64::from(child.time)),
                    (0, i64::from(child.time)),
                ],
                turn: 0,
            },
            child.target(),
        )
        .expect("partial window walk");
    assert!(!found.complete);
    assert_eq!(found.anchors.len(), 1);
    assert_eq!(found.anchors[0].height, 10_000);
}

#[cfg(windows)]
#[test]
fn inaccessible_segment_is_unavailable() {
    use std::os::windows::fs::OpenOptionsExt;
    let folder = Folder::new();
    folder.write(0, &encode(genesis_block(Network::Testnet).header));
    let file = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(file_path(&folder.0, 0))
        .expect("exclusive synthetic file");
    assert!(read_range(&folder.0, 0, 0).is_none());
    drop(file);
    assert!(read_range(&folder.0, 0, 0).is_some());
}

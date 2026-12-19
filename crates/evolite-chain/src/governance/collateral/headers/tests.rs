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
    let anchors = history
        .walk(&folder.0, tip, target, child.target())
        .expect("linked segments");
    assert_eq!(anchors.len(), 1);
    assert_eq!(anchors[0].hash, parent.block_hash());
    assert_eq!(anchors[0].height, 9_999);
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

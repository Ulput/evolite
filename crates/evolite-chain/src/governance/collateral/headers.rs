//! Read-only view of dash-spv v0.46.1 block_headers segments.
//!
//! The storage module is private. Opening another writer can also persist
//! synthetic missing segments. Open only existing files, in bounded ranges.
//! A record is trusted only after recomputing X11 and walking parent hashes
//! down from the live ChainLock. The serialized hash is never an anchor.

use super::check::Anchor;
use crate::governance::outpoints::Tip;
use dash_spv::types::HashedBlockHeader;
use dashcore::consensus::Decodable;
use dashcore::{BlockHash, CompactTarget, Header, Target};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

// dash-spv/src/storage/segments.rs Persistable for HashedBlockHeader.
const RECORDS: u32 = 10_000;
const WIDTH: usize = 112;
const MAX_FILE: u64 = RECORDS as u64 * WIDTH as u64;
const BATCH: u32 = 256;
const MAX_BATCHES: usize = 32;
const MAX_CHECKPOINTS: usize = 512;
const READ_TIME: Duration = Duration::from_secs(4);

fn file_path(dir: &Path, height: u32) -> PathBuf {
    dir.join(format!("segment_{:06}.dat", height / RECORDS))
}

fn read_range(dir: &Path, low: u32, high: u32) -> Option<Vec<u8>> {
    if low > high || high - low >= BATCH || low / RECORDS != high / RECORDS {
        return None;
    }
    let mut file = File::open(file_path(dir, high)).ok()?;
    let metadata = file.metadata().ok()?;
    let len = metadata.len();
    let start = u64::from(low % RECORDS) * WIDTH as u64;
    let end = u64::from(high % RECORDS + 1) * WIDTH as u64;
    if !metadata.is_file() || len > MAX_FILE || !len.is_multiple_of(WIDTH as u64) || end > len {
        return None;
    }
    let mut bytes = vec![0; usize::try_from(end - start).ok()?];
    file.seek(SeekFrom::Start(start)).ok()?;
    file.read_exact(&mut bytes).ok()?;
    Some(bytes)
}

fn sentinel(header: &Header) -> bool {
    header.version.to_consensus() == i32::MAX
        && header.prev_blockhash.to_byte_array() == [0xff; 32]
        && header.merkle_root.to_byte_array() == [0xff; 32]
        && header.time == u32::MAX
        && header.bits.to_consensus() == u32::MAX
        && header.nonce == u32::MAX
}

fn decode(mut record: &[u8], expected: BlockHash, limit: Target) -> Option<Header> {
    let entry = HashedBlockHeader::consensus_decode(&mut record).ok()?;
    let header = *entry.header();
    let target = header.target();
    // Difficulty transitions are checked by the live SPV client. Require
    // canonical nBits, the network's PoW ceiling and the actual work again.
    if !record.is_empty()
        || sentinel(&header)
        || target == Target::ZERO
        || target > limit
        || target.to_compact_lossy() != header.bits
        || *entry.hash() != expected
        || header.validate_pow(target).ok()? != expected
    {
        return None;
    }
    Some(header)
}

fn checked(dir: &Path, anchor: Anchor, limit: Target) -> bool {
    read_range(dir, anchor.height, anchor.height)
        .and_then(|bytes| decode(&bytes, anchor.hash, limit))
        .is_some_and(|header| i64::from(header.time) == anchor.time)
}

/// The largest canonical compact target below Core's mainnet/testnet powLimit
/// (chainparams.cpp, 00000fff...). This is not Bitcoin's Target::MAX.
fn pow_limit() -> Target {
    Target::from_compact(CompactTarget::from_consensus(0x1e0f_ffff))
}

#[derive(Default)]
pub(super) struct History {
    tip: Option<Tip>,
    #[cfg(test)]
    pub(super) synthetic_limit: Option<Target>,
    // Each entry is an already authenticated parent commitment. It remains
    // useful across attempts at this tip, even for an old placement.
    parents: BTreeMap<u32, BlockHash>,
}

impl History {
    fn limit(&self) -> Target {
        #[cfg(test)]
        if let Some(limit) = self.synthetic_limit {
            return limit;
        }
        pow_limit()
    }

    fn reset_if_changed(&mut self, tip: Tip) {
        if self.tip != Some(tip) {
            self.parents.clear();
            self.tip = Some(tip);
        }
        self.parents
            .insert(tip.height, BlockHash::from_byte_array(tip.hash));
    }

    fn remember(&mut self, height: u32, hash: BlockHash) {
        if self.parents.len() >= MAX_CHECKPOINTS {
            // Retain the oldest frontier and the tip for resumable deep reads.
            if let Some(key) = self.parents.keys().nth(1).copied() {
                self.parents.remove(&key);
            }
        }
        self.parents.insert(height, hash);
    }

    fn walk(
        &mut self,
        dir: &Path,
        tip: Tip,
        request: Request,
        limit: Target,
    ) -> Option<Vec<Anchor>> {
        let start = Instant::now();
        self.reset_if_changed(tip);
        if !checked(dir, Anchor::from_tip(tip), limit) {
            return None;
        }
        let (mut high, mut expected) = match request {
            Request::Height(height) => {
                let (&height, &hash) = self.parents.range(height..).next()?;
                (height, hash)
            }
            Request::Window { .. } => (tip.height, BlockHash::from_byte_array(tip.hash)),
        };
        let mut result = Vec::new();
        for _ in 0..MAX_BATCHES {
            if start.elapsed() >= READ_TIME {
                break;
            }
            let low = high.saturating_sub(BATCH - 1).max(high - high % RECORDS);
            let low = match request {
                Request::Height(height) => low.max(height),
                Request::Window { .. } => low,
            };
            let Some(bytes) = read_range(dir, low, high) else {
                break;
            };
            for (height, record) in (low..=high).rev().zip(bytes.rchunks_exact(WIDTH)) {
                let Some(header) = decode(record, expected, limit) else {
                    // A checkpointed store has sentinels before the first
                    // synced height. Never step over a gap or broken link.
                    return (!result.is_empty()).then_some(result);
                };
                let stamp = i64::from(header.time);
                let anchor = Anchor {
                    height,
                    hash: expected,
                    time: stamp,
                };
                expected = header.prev_blockhash;
                match request {
                    Request::Height(wanted) if height == wanted => {
                        self.remember(height, anchor.hash);
                        return Some(vec![anchor]);
                    }
                    Request::Window { oldest } => {
                        result.push(anchor);
                        if stamp < oldest.saturating_sub(2 * 3_600) {
                            return Some(result);
                        }
                    }
                    Request::Height(_) => {}
                }
            }
            let Some(next) = low.checked_sub(1) else {
                break;
            };
            self.remember(next, expected);
            high = next;
        }
        (!result.is_empty()).then_some(result)
    }

    pub(super) async fn read(
        &mut self,
        dir: &Path,
        tip: Tip,
        request: Request,
    ) -> Option<Vec<Anchor>> {
        let mut history = std::mem::take(self);
        let dir = dir.to_owned();
        let (history, result) = tokio::task::spawn_blocking(move || {
            let result = history.walk(&dir, tip, request, history.limit());
            (history, result)
        })
        .await
        .ok()?;
        *self = history;
        result
    }
}

#[derive(Clone, Copy)]
pub(super) enum Request {
    Height(u32),
    Window { oldest: i64 },
}

impl History {
    pub(super) async fn still_active(&self, dir: &Path, tip: Tip, anchor: Anchor) -> bool {
        let limit = self.limit();
        let dir = dir.to_owned();
        tokio::task::spawn_blocking(move || {
            checked(&dir, anchor, limit) && checked(&dir, Anchor::from_tip(tip), limit)
        })
        .await
        .unwrap_or(false)
    }
}

#[cfg(test)]
mod tests;

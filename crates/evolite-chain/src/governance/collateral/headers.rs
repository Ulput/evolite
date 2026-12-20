//! Read-only view of dash-spv v0.46.1 block_headers segments.
//!
//! The storage module is private. Opening another writer can also persist
//! synthetic missing segments. Open only existing files, in bounded ranges.
//! A record is trusted only after recomputing X11 and walking parent hashes
//! down from the live ChainLock or a compiled-in testnet checkpoint. The
//! serialized hash is never an anchor.

use super::check::Anchor;
use crate::governance::outpoints::Tip;
use dash_spv::chain::CheckpointManager;
use dash_spv::types::HashedBlockHeader;
use dashcore::consensus::Decodable;
use dashcore::{BlockHash, CompactTarget, Header, Network, Target};
use std::collections::{BTreeMap, HashSet};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

// dash-spv/src/storage/segments.rs Persistable for HashedBlockHeader.
const RECORDS: u32 = 10_000;
const WIDTH: usize = 112;
const MAX_FILE: u64 = RECORDS as u64 * WIDTH as u64;
const BATCH: u32 = 256;
// Covers one embedded checkpoint interval (50_000 blocks) with margin.
const MAX_BATCHES: usize = 256;
const MAX_CHECKPOINTS: usize = 512;
const READ_TIME: Duration = Duration::from_secs(8);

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

pub(super) struct Found {
    pub anchors: Vec<Anchor>,
    pub complete: bool,
}

#[derive(Default)]
pub(super) struct History {
    tip: Option<Tip>,
    #[cfg(test)]
    pub(super) synthetic_limit: Option<Target>,
    #[cfg(test)]
    pub(super) synthetic_checkpoints: Vec<Anchor>,
    #[cfg(test)]
    pub(super) synthetic_batches: Option<usize>,
    // Each entry is an already authenticated parent commitment. It remains
    // useful across attempts at this tip, even for an old placement.
    parents: BTreeMap<u32, BlockHash>,
    // Anchors validated back from a compiled-in checkpoint. They stay on the
    // canonical branch when the live tip moves.
    canonical: BTreeMap<u32, BlockHash>,
}

impl History {
    fn limit(&self) -> Target {
        #[cfg(test)]
        if let Some(limit) = self.synthetic_limit {
            return limit;
        }
        pow_limit()
    }

    fn max_batches(&self) -> usize {
        #[cfg(test)]
        if let Some(batches) = self.synthetic_batches {
            return batches;
        }
        MAX_BATCHES
    }

    fn reset_if_changed(&mut self, tip: Tip) {
        if self.tip != Some(tip) {
            self.parents.clear();
            self.tip = Some(tip);
        }
        self.parents
            .insert(tip.height, BlockHash::from_byte_array(tip.hash));
    }

    fn remember(map: &mut BTreeMap<u32, BlockHash>, height: u32, hash: BlockHash) {
        if map.len() >= MAX_CHECKPOINTS {
            // Retain the oldest frontier and the tip for resumable deep reads.
            if let Some(key) = map.keys().nth(1).copied() {
                map.remove(&key);
            }
        }
        map.insert(height, hash);
    }

    fn checkpoints(&self, tip: u32) -> Vec<Anchor> {
        #[cfg(test)]
        if !self.synthetic_checkpoints.is_empty() {
            let mut checkpoints: Vec<Anchor> = self
                .synthetic_checkpoints
                .iter()
                .copied()
                .filter(|checkpoint| checkpoint.height <= tip)
                .collect();
            checkpoints.sort_by_key(|checkpoint| checkpoint.height);
            return checkpoints;
        }
        CheckpointManager::for_network(Network::Testnet)
            .checkpoints()
            .take_while(|checkpoint| checkpoint.height() <= tip)
            .map(|checkpoint| Anchor {
                height: checkpoint.height(),
                hash: *checkpoint.hash(),
                time: i64::from(checkpoint.header().header().time),
            })
            .collect()
    }

    fn start_height(
        &self,
        height: u32,
        tip: Tip,
        checkpoints: &[Anchor],
    ) -> Option<(u32, BlockHash, bool)> {
        if height > tip.height {
            return None;
        }
        let mut best: Option<(u32, BlockHash, bool)> = None;
        let mut consider = |candidate_height: u32, hash: BlockHash, canonical: bool| {
            if candidate_height < height || candidate_height > tip.height {
                return;
            }
            match best {
                Some((best_height, ..)) if best_height <= candidate_height => {}
                _ => best = Some((candidate_height, hash, canonical)),
            }
        };
        consider(tip.height, BlockHash::from_byte_array(tip.hash), false);
        if let Some((&height, &hash)) = self.parents.range(height..=tip.height).next() {
            consider(height, hash, false);
        }
        if let Some((&height, &hash)) = self.canonical.range(height..=tip.height).next() {
            consider(height, hash, true);
        }
        if let Some(checkpoint) = checkpoints
            .iter()
            .find(|checkpoint| checkpoint.height >= height && checkpoint.height <= tip.height)
        {
            consider(checkpoint.height, checkpoint.hash, true);
        }
        best
    }

    fn walk(&mut self, dir: &Path, tip: Tip, request: Request, limit: Target) -> Option<Found> {
        let start = Instant::now();
        self.reset_if_changed(tip);
        if !checked(dir, Anchor::from_tip(tip), limit) {
            return None;
        }
        let checkpoints = self.checkpoints(tip.height);
        let max_batches = self.max_batches();
        let mut budget = 0usize;
        match request {
            Request::Height(wanted) => {
                let (start_height, hash, canonical) =
                    self.start_height(wanted, tip, &checkpoints)?;
                let mut high = start_height;
                let mut expected = hash;
                for _ in 0..MAX_BATCHES {
                    if start.elapsed() >= READ_TIME {
                        return None;
                    }
                    let low = high
                        .saturating_sub(BATCH - 1)
                        .max(high - high % RECORDS)
                        .max(wanted);
                    let bytes = read_range(dir, low, high)?;
                    for (height, record) in (low..=high).rev().zip(bytes.rchunks_exact(WIDTH)) {
                        let header = decode(record, expected, limit)?;
                        let anchor = Anchor {
                            height,
                            hash: expected,
                            time: i64::from(header.time),
                        };
                        expected = header.prev_blockhash;
                        if height == wanted {
                            Self::remember(
                                if canonical {
                                    &mut self.canonical
                                } else {
                                    &mut self.parents
                                },
                                height,
                                anchor.hash,
                            );
                            return Some(Found {
                                anchors: vec![anchor],
                                complete: true,
                            });
                        }
                    }
                    let Some(next) = low.checked_sub(1) else {
                        return None;
                    };
                    Self::remember(
                        if canonical {
                            &mut self.canonical
                        } else {
                            &mut self.parents
                        },
                        next,
                        expected,
                    );
                    high = next;
                }
                None
            }
            Request::Windows { intervals, turn } => {
                let mut passes: Vec<(Anchor, bool, i64)> = Vec::new();
                for (start_time, end_time) in intervals {
                    let (anchor, canonical) = match checkpoints.iter().find(|checkpoint| {
                        checkpoint.time >= end_time && checkpoint.height <= tip.height
                    }) {
                        Some(checkpoint) => (*checkpoint, true),
                        None => (Anchor::from_tip(tip), false),
                    };
                    if let Some(pass) = passes
                        .iter_mut()
                        .find(|pass| pass.0.height == anchor.height && pass.0.hash == anchor.hash)
                    {
                        pass.2 = pass.2.min(start_time);
                    } else {
                        passes.push((anchor, canonical, start_time));
                    }
                }
                // Rotate the first pass across retries so a short budget cannot
                // permanently starve a later window; anchors are rebuilt for
                // this tip, so no remembered branch is trusted here.
                if !passes.is_empty() {
                    let start_pass = (turn % passes.len() as u64) as usize;
                    passes.rotate_left(start_pass);
                }
                let mut result = Vec::new();
                let mut seen = HashSet::new();
                let mut complete = true;
                for (anchor, canonical, oldest) in passes {
                    let mut high = anchor.height;
                    let mut expected = anchor.hash;
                    let stop = oldest.saturating_sub(2 * 3_600);
                    let mut finished = false;
                    loop {
                        if budget >= max_batches || start.elapsed() >= READ_TIME {
                            complete = false;
                            break;
                        }
                        budget += 1;
                        let low = high.saturating_sub(BATCH - 1).max(high - high % RECORDS);
                        let Some(bytes) = read_range(dir, low, high) else {
                            complete = false;
                            break;
                        };
                        let mut broken = false;
                        for (height, record) in (low..=high).rev().zip(bytes.rchunks_exact(WIDTH)) {
                            let Some(header) = decode(record, expected, limit) else {
                                // A checkpointed store has sentinels before the first
                                // synced height. Never step over a gap or broken link.
                                broken = true;
                                break;
                            };
                            let stamp = i64::from(header.time);
                            let anchor = Anchor {
                                height,
                                hash: expected,
                                time: stamp,
                            };
                            expected = header.prev_blockhash;
                            if seen.insert(height) {
                                result.push(anchor);
                            }
                            if height == 0 || stamp < stop {
                                finished = true;
                                break;
                            }
                        }
                        if broken {
                            complete = false;
                            break;
                        }
                        if finished {
                            break;
                        }
                        let Some(next) = low.checked_sub(1) else {
                            break;
                        };
                        Self::remember(
                            if canonical {
                                &mut self.canonical
                            } else {
                                &mut self.parents
                            },
                            next,
                            expected,
                        );
                        high = next;
                    }
                }
                Some(Found {
                    anchors: result,
                    complete,
                })
            }
        }
    }

    pub(super) async fn read(&mut self, dir: &Path, tip: Tip, request: Request) -> Option<Found> {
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
    Windows {
        intervals: [(i64, i64); 3],
        turn: u64,
    },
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

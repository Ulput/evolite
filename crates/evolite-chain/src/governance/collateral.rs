//! Collateral evidence is scoped to the exact fee transaction and live branch.
//! Neither a DAPI placement, a peer announcement nor a cache entry is proof.

mod check;
mod conflict;
mod headers;
#[cfg(test)]
mod pilot;
mod scan;
mod source;
#[cfg(test)]
mod tests;

use super::outpoints::Tip;
use super::session::Session;
use crate::chain::Chain;
use check::{Anchor, Target, locate, placement_matches};
use dashcore::{Block, BlockHash, Network};
use evolite_gov::{GovernanceObject, GovernanceParams, params, validate_proposal};
use headers::{History, Request};
use source::{Live, Source};
use std::collections::{HashMap, VecDeque};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Semaphore;
use tokio::time::timeout;

const MIB: usize = 1024 * 1024;
const MAX_BLOCK: usize = 2 * MIB + 1024;
const CACHE_BYTES: usize = 8 * MIB;
const DEADLINE: Duration = Duration::from_secs(20);
const REQUEST_TIME: Duration = Duration::from_secs(4);
static SCANS: Semaphore = Semaphore::const_new(2);

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) struct Evidence {
    pub object_hash: [u8; 32],
    pub txid: [u8; 32],
    pub block_hash: [u8; 32],
    pub height: u32,
    pub vout: u32,
    pub amount: u64,
    pub checked_anchor: [u8; 32],
    pub confirmations: u32,
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum Proof {
    Verified(Evidence),
    Pending(u32),
    NotProven,
    NotLocated,
    Unavailable,
}

pub(super) struct Verifier {
    directory: PathBuf,
    peers: Vec<SocketAddr>,
    peers_at: Option<Tip>,
    history: History,
    branch: Option<Tip>,
    cursors: scan::Cursors,
    blocks: BlockCache,
    known: HashMap<Target, u32>,
}

#[derive(Default)]
struct BlockCache {
    entries: VecDeque<(BlockHash, Arc<Block>, usize)>,
    bytes: usize,
}

impl BlockCache {
    fn get(&self, key: BlockHash) -> Option<Arc<Block>> {
        self.entries
            .iter()
            .find(|row| row.0 == key)
            .map(|row| row.1.clone())
    }

    fn insert(&mut self, anchor: Anchor, block: Block) -> Option<Arc<Block>> {
        if !anchor.authenticates(&block) {
            return None;
        }
        let size = block.size();
        if size > MAX_BLOCK {
            return None;
        }
        while self.bytes + size > CACHE_BYTES || self.entries.len() >= 512 {
            let (_, _, removed) = self.entries.pop_front()?;
            self.bytes -= removed;
        }
        let block = Arc::new(block);
        self.entries.push_back((anchor.hash, block.clone(), size));
        self.bytes += size;
        Some(block)
    }
}

struct Attempt<'a, S: Source> {
    source: &'a S,
    rules: GovernanceParams,
    target: Target,
    tip: Tip,
    bytes: usize,
    blocks: usize,
    missed: bool,
}

impl<S: Source> Attempt<'_, S> {
    fn available(&self) -> bool {
        self.blocks > 0 && self.bytes >= MAX_BLOCK
    }

    fn charge(&mut self, response: Option<&Block>) {
        self.blocks = self.blocks.saturating_sub(1);
        // Charge the entire decode allowance on an error, since the wire size
        // is unknown. A successful response contains the raw consensus block.
        let bytes = response.map_or(MAX_BLOCK, |block| block.size() + 1024);
        self.bytes = self.bytes.saturating_sub(bytes);
    }
}

impl Verifier {
    pub(super) fn new(data_dir: &Path) -> Self {
        Self {
            directory: data_dir
                .join("spv")
                .join(crate::network::name())
                .join("block_headers"),
            peers: Vec::new(),
            peers_at: None,
            history: History::default(),
            branch: None,
            cursors: scan::Cursors::default(),
            blocks: BlockCache::default(),
            known: HashMap::new(),
        }
    }

    /// The caller supplies only active, verified and non-local SML peers.
    pub(super) fn set_peers(&mut self, tip: Tip, peers: &[SocketAddr]) {
        self.peers_at = Some(tip);
        self.peers = peers.to_vec();
    }

    pub(super) async fn verify(
        &mut self,
        chain: &Chain,
        session: &mut Session,
        object: &GovernanceObject,
        first_seen: i64,
        expected: Tip,
    ) -> Proof {
        self.verify_live(
            Live::new(chain, Some(session)),
            object,
            first_seen,
            expected,
        )
        .await
    }

    pub(super) async fn verify_local_or_dapi(
        &mut self,
        chain: &Chain,
        object: &GovernanceObject,
        first_seen: i64,
        expected: Tip,
    ) -> Proof {
        self.verify_live(Live::new(chain, None), object, first_seen, expected)
            .await
    }

    async fn verify_live(
        &mut self,
        source: Live<'_>,
        object: &GovernanceObject,
        first_seen: i64,
        expected: Tip,
    ) -> Proof {
        let Ok(_permit) = SCANS.try_acquire() else {
            return Proof::Unavailable;
        };
        timeout(
            DEADLINE,
            self.verify_inner(&source, object, first_seen, expected),
        )
        .await
        .unwrap_or(Proof::Unavailable)
    }

    async fn verify_inner(
        &mut self,
        source: &impl Source,
        object: &GovernanceObject,
        first_seen: i64,
        expected: Tip,
    ) -> Proof {
        let network = crate::network::dash();
        if network != Network::Testnet || source.current().await != Some(expected) {
            return Proof::Unavailable;
        }
        if !object.is_proposal()
            || object.encode().is_err()
            || validate_proposal(&object.data, network, expected.time, false, true).is_err()
        {
            return Proof::NotProven;
        }
        if self.branch != Some(expected) {
            self.cursors = scan::Cursors::default();
            self.branch = Some(expected);
        }
        let Ok(rules) = params(network) else {
            return Proof::Unavailable;
        };
        let mut attempt = Attempt {
            source,
            rules,
            target: Target::from(object),
            tip: expected,
            bytes: 64 * MIB,
            blocks: 800,
            missed: false,
        };
        let found = self.search(&mut attempt, object.time, first_seen).await;
        let Some((anchor, result)) = found else {
            return if attempt.missed || source.current().await != Some(expected) {
                Proof::Unavailable
            } else {
                Proof::NotLocated
            };
        };
        if !self
            .history
            .still_active(&self.directory, expected, anchor)
            .await
            || source.current().await != Some(expected)
        {
            return Proof::Unavailable;
        }
        if self.known.len() >= 4096 {
            self.known.clear();
        }
        self.known.insert(attempt.target, anchor.height);
        result
    }

    async fn at_height(&mut self, tip: Tip, height: u32) -> Option<Anchor> {
        self.history
            .read(&self.directory, tip, Request::Height(height))
            .await?
            .anchors
            .pop()
    }

    async fn hint(&mut self, attempt: &mut Attempt<'_, impl Source>) -> Option<Anchor> {
        attempt.bytes = attempt.bytes.checked_sub(MAX_BLOCK)?;
        let response = timeout(REQUEST_TIME, attempt.source.placement(attempt.target.txid))
            .await
            .ok()??;
        if response.height > attempt.tip.height
            || response.transaction.txid() != attempt.target.txid
        {
            return None;
        }
        let anchor = self.at_height(attempt.tip, response.height).await?;
        placement_matches(
            attempt.target,
            anchor,
            response.height,
            response.block_hash,
            &response.transaction,
        )
        .then_some(anchor)
    }

    async fn search(
        &mut self,
        attempt: &mut Attempt<'_, impl Source>,
        object_time: i64,
        first_seen: i64,
    ) -> Option<(Anchor, Proof)> {
        let key = attempt.target;
        if let Some(height) = self.known.get(&key).copied()
            && let Some(anchor) = self.at_height(attempt.tip, height).await
            && let Some(result) = self.probe(attempt, anchor).await
        {
            return Some((anchor, result));
        }
        if let Some(anchor) = self.hint(attempt).await
            && let Some(result) = self.probe(attempt, anchor).await
        {
            return Some((anchor, result));
        }
        let cursor = self.cursors.next(key, first_seen);
        let windows = cursor.windows(object_time, attempt.tip.time);
        let request = Request::Windows {
            intervals: windows.intervals(),
            turn: cursor.turn(),
        };
        let Some(found) = self
            .history
            .read(&self.directory, attempt.tip, request)
            .await
        else {
            attempt.missed = true;
            return None;
        };
        if !found.complete {
            attempt.missed = true;
        }
        let candidates = cursor.pending(&found.anchors, &windows);
        for anchor in candidates {
            if !attempt.available() {
                attempt.missed = true;
                break;
            }
            if let Some(result) = self.probe(attempt, anchor).await {
                return Some((anchor, result));
            }
            // Only a checked block can close a height in the search window.
            if self.blocks.get(anchor.hash).is_some() {
                self.cursors.mark(key, anchor.height);
            }
        }
        None
    }

    async fn probe(
        &mut self,
        attempt: &mut Attempt<'_, impl Source>,
        anchor: Anchor,
    ) -> Option<Proof> {
        let block = match self.blocks.get(anchor.hash) {
            Some(block) => block,
            None => {
                let Some(block) = self.fetch(attempt, anchor).await else {
                    attempt.missed = true;
                    return None;
                };
                block
            }
        };
        locate(&block, attempt.target, anchor, attempt.tip, &attempt.rules)
    }

    async fn fetch(
        &mut self,
        attempt: &mut Attempt<'_, impl Source>,
        anchor: Anchor,
    ) -> Option<Arc<Block>> {
        if !attempt.available() {
            return None;
        }
        let block = timeout(REQUEST_TIME, attempt.source.block(anchor.hash))
            .await
            .ok()
            .flatten();
        attempt.charge(block.as_ref());
        if let Some(block) = block.and_then(|block| self.blocks.insert(anchor, block)) {
            return Some(block);
        }
        if self.peers_at != Some(attempt.tip) || self.peers.is_empty() || !attempt.available() {
            return None;
        }
        let block = timeout(
            REQUEST_TIME,
            attempt
                .source
                .peer_block(attempt.rules.network, &self.peers, anchor.hash),
        )
        .await
        .ok()
        .flatten();
        attempt.charge(block.as_ref());
        self.blocks.insert(anchor, block?)
    }
}

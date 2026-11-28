//! evolite's own guards of the header sync (PV15: rust-dashcore v0.46.1 copy). Every patch's
//! state and limits are here, so the upstream files carry only the calls; see
//! `vendor/rust-dashcore/EVOLITE.md`.

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use dashcore::network::message::NetworkMessage;
use dashcore::network::message_blockdata::GetHeadersMessage;
use dashcore::BlockHash;

use super::BlockHeadersManager;
use crate::chain::ChainWork;
use crate::error::SyncResult;
use crate::network::NetworkManager;
use crate::storage::{BlockHeaderStorage, MetadataStorage};
use crate::types::HashedBlockHeader;

/// evolite (No. 5, the fork, SPV item 1б): a peer is asked with our block locator at most this
/// often, however many headers it sends that extend nothing we store.
pub(super) const LOCATOR_ASK_INTERVAL: Duration = Duration::from_secs(30);

/// evolite (No. 5): the deepest fork weighed. A peer answers a locator with at most 2000 headers,
/// so a branch off further below our tip can't outweigh our part in one answer; it is not
/// followed, and our part is not loaded for it (a peer can't make us read the store back to the
/// checkpoint with one header). ChainLocks keep honest forks a few blocks deep.
pub(super) const MAX_FORK_DEPTH: u32 = 2016;

/// evolite (F6): the most block announcements held at once. A peer's `inv` may list any number
/// of hashes; past this, new ones are dropped until held ones arrive or expire.
pub(super) const MAX_PENDING_ANNOUNCEMENTS: usize = 500;

/// evolite (F6): how long a complete initial sync keeps asking for the blocks announced during
/// it, from the first time it waits for them, before it completes without them. What is still
/// pending then is left to the post-sync fallback in `tick`.
pub(super) const PENDING_ANNOUNCEMENTS_SYNC_WAIT: Duration = Duration::from_secs(20);

/// evolite (BUG-281): a tip no older than this, by its header's time, is fresh: an empty answer
/// on it completes the header sync.
pub(super) const TIP_FRESH_FOR: Duration = Duration::from_secs(2 * 60 * 60);

/// evolite (BUG-281): or a tip at most this many blocks under the connected peers' best height.
pub(super) const TIP_HEIGHT_MARGIN: u32 = 6;

/// evolite (BUG-281): how long the peer asked past a stale tip has to answer; silent past it, it
/// counts as one more «nothing more», so a peer that never answers can't hold the sync open.
pub(super) const ASKED_PEER_WAIT: Duration = Duration::from_secs(20);

/// evolite (BUG-281 r1, half of No. 18): with exactly one peer connected, its «nothing more» on a
/// stale tip is all peers' at once; a second one is waited for this long before the sync
/// completes on it.
pub(super) const SECOND_PEER_WAIT: Duration = Duration::from_secs(30);

/// evolite's state in [`super::BlockHeadersManager`].
#[derive(Debug, Default)]
pub(super) struct HeaderGuards {
    /// evolite (F6): when a complete initial sync first waited for announced blocks; the wait
    /// is bounded from then, whatever is announced meanwhile.
    pub(super) announcements_wait_started: Option<Instant>,
    /// evolite (BUG-281): the connected peers, from `PeersUpdated`.
    pub(super) peers: Vec<SocketAddr>,
    /// evolite (BUG-281): the peers that answered «nothing more» on the current stale tip.
    pub(super) empty_on_stale_tip: HashSet<SocketAddr>,
    /// evolite (BUG-281 r1): the tip height `empty_on_stale_tip` is about.
    pub(super) stale_tip_height: Option<u32>,
    /// evolite (BUG-281): since when the peer asked past a stale tip is waited for.
    pub(super) asked_since: Option<Instant>,
    /// evolite (BUG-281 r1): since when a second peer is waited for.
    pub(super) second_peer_wait_since: Option<Instant>,
    /// evolite (No. 5): when each peer was last asked with our locator.
    pub(super) locator_asked: HashMap<SocketAddr, Instant>,
}

/// evolite (No. 5): the total proof of work of `headers`.
pub(super) fn work<'a>(headers: impl IntoIterator<Item = &'a HashedBlockHeader>) -> ChainWork {
    headers.into_iter().fold(ChainWork::zero(), |work, header| work.add_header(header.header()))
}

impl<H: BlockHeaderStorage, M: MetadataStorage> BlockHeadersManager<H, M> {
    /// evolite (No. 5, SPV item 1б): a block locator of the stored chain, as Dash Core builds one
    /// (`CChain::GetLocator`): the tip, the nine before it, then steps doubling back, and the
    /// lowest stored header last. A peer on another branch answers it from our common ancestor;
    /// asked with the tip's hash alone, it answers from genesis.
    pub(super) async fn locator(&self) -> SyncResult<Vec<BlockHash>> {
        let storage = self.header_storage.read().await;
        let Some(tip) = storage.get_tip_height().await else {
            return Ok(vec![]);
        };
        let start = storage.get_start_height().await.unwrap_or(0).min(tip);
        let mut heights = Vec::new();
        let (mut height, mut step) = (tip, 1u32);
        loop {
            heights.push(height);
            if height <= start {
                break;
            }
            if heights.len() >= 10 {
                step = step.saturating_mul(2);
            }
            height = height.saturating_sub(step).max(start);
        }
        let mut locator = Vec::with_capacity(heights.len());
        for height in heights {
            if let Some(header) = storage.get_header(height).await? {
                locator.push(*header.hash());
            }
        }
        Ok(locator)
    }

    /// evolite (No. 5): whether a branch off the stored chain at `fork_height` has strictly more
    /// proof of work than our chain from there to the tip. `headers` may start with headers we
    /// store (an answer to our locator resends our common part): only those after it count. On
    /// equal work we stay on the chain seen first, as Dash Core does. Not held: a branch that
    /// grows past ours comes again whole, in the answer to our locator (`ask_with_locator`).
    pub(super) async fn branch_has_more_work(
        &self,
        fork_height: u32,
        headers: &[HashedBlockHeader],
    ) -> SyncResult<bool> {
        let storage = self.header_storage.read().await;
        let Some(tip) = storage.get_tip_height().await else {
            return Ok(false);
        };
        if tip.saturating_sub(fork_height) > MAX_FORK_DEPTH {
            tracing::warn!(
                "Ignoring a fork at height {}, {} blocks under our tip {}",
                fork_height,
                tip - fork_height,
                tip
            );
            return Ok(false);
        }
        let mut branch = Vec::with_capacity(headers.len());
        for header in headers {
            if branch.is_empty()
                && storage.get_header_height_by_hash(header.hash()).await?.is_some()
            {
                continue;
            }
            branch.push(header);
        }
        let ours = storage.load_headers(fork_height + 1..tip + 1).await?;
        let more = work(branch.iter().copied()) > work(&ours);
        tracing::info!(
            "A fork at height {} ({} headers against our {}): {}",
            fork_height,
            branch.len(),
            ours.len(),
            if more {
                "more work, following it"
            } else {
                "not more work, staying on ours"
            }
        );
        Ok(more)
    }

    /// evolite (No. 5, SPV item 1б): `getheaders` with our locator to `peer`, at most once per
    /// [`LOCATOR_ASK_INTERVAL`] each. Whether it was sent.
    pub(super) async fn ask_with_locator(
        &mut self,
        peer: SocketAddr,
        network: &Arc<dyn NetworkManager>,
    ) -> SyncResult<bool> {
        let now = Instant::now();
        self.guards.locator_asked.retain(|_, at| now.duration_since(*at) < LOCATOR_ASK_INTERVAL);
        if self.guards.locator_asked.contains_key(&peer) {
            return Ok(false);
        }
        let locator = self.locator().await?;
        if locator.is_empty() {
            return Ok(false);
        }
        tracing::info!(
            "{} sent headers that extend nothing we store: asking it from our locator",
            peer
        );
        self.guards.locator_asked.insert(peer, now);
        let message =
            NetworkMessage::GetHeaders(GetHeadersMessage::new(locator, BlockHash::all_zeros()));
        Ok(network.send_to(peer, message).await)
    }

    /// evolite (No. 5, SPV item 1б): the tip segment's next `getheaders` carries our whole
    /// locator when it asks from our stored tip, not the tip's hash alone.
    pub(super) async fn refresh_tip_locator(&mut self) -> SyncResult<()> {
        let locator = self.locator().await?;
        self.pipeline.set_tip_locator(&locator);
        Ok(())
    }
}

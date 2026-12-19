//! A wallet-scoped pool of independent outgoing governance connections.
use std::collections::HashSet;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use std::time::Duration;

use dashcore::consensus::{deserialize, serialize};
use dashcore::network::message_blockdata::Inventory;
use dashcore::{Block, BlockHash, Network};
use tokio::task::JoinSet;
use tokio::time::timeout;

use super::peer::{ANSWER, Peer};
use super::peers::{self, ANNOUNCE, ECHO, History, Role};

mod delivery;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Error {
    NoPeers,
    InvalidPayload,
    Network,
    Timeout,
    Protocol,
    Limit,
    Cooldown,
    Entropy,
}

#[derive(Default, Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Delivery {
    pub accepted: u8,
    pub confirmed: u8,
}

pub(super) struct Session {
    network: Network,
    pub(super) peers: Vec<Peer>,
    pub(super) history: History,
    pub(super) ttl: Duration,
}

impl Session {
    pub(super) fn new(network: Network) -> Result<Self, Error> {
        if network != Network::Testnet {
            return Err(Error::Network);
        }
        let params = evolite_gov::params(network).map_err(|_| Error::Network)?;
        Ok(Self {
            network,
            peers: Vec::new(),
            history: History::default(),
            ttl: Duration::from_secs(params.fulfill_request_expire as u64),
        })
    }

    /// The caller supplies only active endpoints from a verified tip SML.
    /// Drop old sockets before rotation so a reconnect cannot exceed five.
    pub(super) async fn connect(
        &mut self,
        verified: &[SocketAddr],
        own: &[SocketAddr],
        tip_height: u32,
    ) -> Result<usize, Error> {
        let previous: Vec<_> = self.peers.drain(..).map(|p| p.addr).collect();
        let mut candidates = peers::candidates(self.network, verified, own, &previous)?;
        let announcements = Arc::<AtomicUsize>::default();
        for _ in 0..3 {
            let mut jobs = JoinSet::new();
            let mut announce = self.announce_endpoints().len();
            let mut echo = self.peers.len() - announce;
            let mut attempted = HashSet::new();
            for &addr in &candidates {
                if announce == ANNOUNCE && echo == ECHO {
                    break;
                }
                let role = self.history.role(addr).unwrap_or(if announce < ANNOUNCE {
                    Role::Announce
                } else {
                    Role::Echo
                });
                match role {
                    Role::Announce if announce < ANNOUNCE => announce += 1,
                    Role::Echo if echo < ECHO => echo += 1,
                    _ => continue,
                }
                attempted.insert(addr);
                jobs.spawn(Peer::connect(self.network, addr, role, tip_height));
            }
            if attempted.is_empty() {
                break;
            }
            candidates.retain(|addr| !attempted.contains(addr));
            while let Some(result) = jobs.join_next().await {
                if let Ok(Ok(mut peer)) = result {
                    self.history.assign(peer.addr, peer.role)?;
                    peer.announcements = Arc::clone(&announcements);
                    self.peers.push(peer);
                }
            }
        }
        if self.peers.is_empty() {
            Err(Error::NoPeers)
        } else {
            Ok(self.peer_count())
        }
    }

    pub(super) fn retain_verified(&mut self, verified: &[SocketAddr], own: &[SocketAddr]) {
        self.peers
            .retain(|p| verified.contains(&p.addr) && peers::eligible(self.network, p.addr, own));
    }

    pub(super) fn ready(&self) -> bool {
        self.peers.len() == ANNOUNCE + ECHO && self.announce_endpoints().len() == ANNOUNCE
    }

    pub(super) fn peer_count(&self) -> usize {
        self.peers.len()
    }

    /// Recheck liveness immediately before preparing or signing a vote.
    pub(super) async fn probe(&mut self) -> bool {
        if !self.ready() {
            return false;
        }
        self.exchange(
            |_| true,
            Duration::from_secs(10),
            |mut peer| async move {
                let result = peer.probe().await;
                (peer, result)
            },
        )
        .await;
        self.ready()
    }

    pub(super) fn announce_endpoints(&self) -> Vec<SocketAddr> {
        self.peers
            .iter()
            .filter(|p| p.role == Role::Announce)
            .map(|p| p.addr)
            .collect()
    }

    /// Move sockets into scoped tasks. A timeout, malformed response or
    /// cancelled caller discards the affected socket and its partial writes.
    pub(super) async fn exchange<T, F, Fut>(
        &mut self,
        selected: impl Fn(&Peer) -> bool,
        deadline: Duration,
        request: F,
    ) -> Vec<T>
    where
        T: Send + 'static,
        F: Fn(Peer) -> Fut,
        Fut: Future<Output = (Peer, Result<T, Error>)> + Send + 'static,
    {
        let mut jobs = JoinSet::new();
        for peer in std::mem::take(&mut self.peers) {
            if selected(&peer) {
                jobs.spawn(timeout(deadline, request(peer)));
            } else {
                self.peers.push(peer);
            }
        }
        let mut results = Vec::new();
        while let Some(result) = jobs.join_next().await {
            if let Ok(Ok((peer, Ok(value)))) = result {
                results.push(value);
                if !peer.retired {
                    self.peers.push(peer);
                }
            }
        }
        results
    }

    /// Proof fallback over the same bounded pool. Only the current tip's
    /// verified non-local, non-SPV endpoints may serve this request.
    pub(super) async fn fetch_block(
        &mut self,
        network: Network,
        verified: &[SocketAddr],
        hash: BlockHash,
    ) -> Option<Block> {
        if network != self.network || network != Network::Testnet {
            return None;
        }
        let index = self
            .peers
            .iter()
            .position(|p| verified.contains(&p.addr) && peers::eligible(network, p.addr, &[]));
        if let Some(index) = index {
            // Owning the socket across await ensures cancellation never
            // returns a half-written frame to the live governance pool.
            let mut peer = self.peers.remove(index);
            let block = timeout(ANSWER, request_block(&mut peer, hash))
                .await
                .ok()?
                .ok()?;
            self.peers.push(peer);
            return block;
        }
        if self.peers.len() >= ANNOUNCE + ECHO {
            return None;
        }
        let endpoint = verified
            .iter()
            .copied()
            .find(|&p| peers::eligible(network, p, &[]))?;
        let mut peer = Peer::connect(network, endpoint, Role::Echo, 0).await.ok()?;
        timeout(ANSWER, request_block(&mut peer, hash))
            .await
            .ok()?
            .ok()?
    }
}

/// The verifier independently checks the Merkle root, active header and
/// collateral. This layer only correlates the block with its request.
async fn request_block(peer: &mut Peer, hash: BlockHash) -> Result<Option<Block>, Error> {
    let request = serialize(&vec![Inventory::Block(hash)]);
    peer.send("getdata", &request).await?;
    loop {
        let frame = peer.receive().await?;
        match frame.command.as_str() {
            "block" => {
                let block: Block = deserialize(&frame.payload).map_err(|_| Error::Protocol)?;
                if block.block_hash() != hash {
                    return Err(Error::Protocol);
                }
                return Ok(Some(block));
            }
            "inv" => peer.defer(&frame.payload)?,
            "notfound" if frame.payload == request => return Ok(None),
            "notfound" | "reject" => return Err(Error::Protocol),
            _ => {}
        }
    }
}

#[cfg(test)]
pub(super) mod tests;

//! All I/O for a verification attempt goes through the same source. The offline
//! verifier tests have no live Chain and cannot fall through to a network call.

use super::{MAX_BLOCK, Tip};
use crate::chain::Chain;
use crate::governance::{outpoints, session::Session};
use dashcore::{Block, BlockHash, Network, Transaction, Txid};
use std::net::SocketAddr;
use tokio::sync::Mutex;

pub(super) struct Placement {
    pub transaction: Transaction,
    pub height: u32,
    pub block_hash: Option<BlockHash>,
}

pub(super) trait Source: Sync {
    fn current(&self) -> impl Future<Output = Option<Tip>> + Send;
    fn placement(&self, id: Txid) -> impl Future<Output = Option<Placement>> + Send;
    fn block(&self, hash: BlockHash) -> impl Future<Output = Option<Block>> + Send;
    fn peer_block(
        &self,
        network: Network,
        verified: &[SocketAddr],
        hash: BlockHash,
    ) -> impl Future<Output = Option<Block>> + Send;
}

fn settings() -> dash_sdk::RequestSettings {
    dash_sdk::RequestSettings {
        max_decoding_message_size: Some(MAX_BLOCK),
        retries: Some(0),
        ban_failed_address: Some(false),
        ..Default::default()
    }
}

/// A read-only recovery has no path to a governance socket, even when a
/// previous foreground synchronization populated the peer list.
pub(super) struct Live<'a> {
    chain: &'a Chain,
    session: Option<Mutex<&'a mut Session>>,
}

impl<'a> Live<'a> {
    pub fn new(chain: &'a Chain, session: Option<&'a mut Session>) -> Self {
        Self {
            chain,
            session: session.map(Mutex::new),
        }
    }
}

impl Source for Live<'_> {
    async fn current(&self) -> Option<Tip> {
        outpoints::tip(self.chain).await
    }

    async fn placement(&self, id: Txid) -> Option<Placement> {
        let response = self
            .chain
            .sdk()
            .await
            .ok()?
            .get_transaction_placement(&id.to_string(), settings())
            .await
            .ok()??;
        Some(Placement {
            transaction: response.transaction,
            height: response.height,
            block_hash: response.block_hash,
        })
    }

    async fn block(&self, hash: BlockHash) -> Option<Block> {
        self.chain
            .sdk()
            .await
            .ok()?
            .get_block_by_hash(&hash, settings())
            .await
            .ok()?
    }

    async fn peer_block(
        &self,
        network: Network,
        verified: &[SocketAddr],
        hash: BlockHash,
    ) -> Option<Block> {
        self.session
            .as_ref()?
            .lock()
            .await
            .fetch_block(network, verified, hash)
            .await
    }
}

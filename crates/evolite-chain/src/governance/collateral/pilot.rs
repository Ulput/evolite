//! Offline block source. The normal verifier still walks the persisted header
//! chain, checks the Merkle root, finds the burn and calculates its depth.
use super::source::Placement;
use super::*;
use crate::reliability::proposal::SourceData;
use dashcore::Txid;
use std::net::SocketAddr;

impl Source for SourceData {
    async fn current(&self) -> Option<Tip> {
        self.available.then(|| self.anchor())
    }

    async fn placement(&self, _: Txid) -> Option<Placement> {
        None
    }

    async fn block(&self, hash: BlockHash) -> Option<Block> {
        self.blocks.iter().find(|b| b.block_hash() == hash).cloned()
    }

    async fn peer_block(&self, _: Network, _: &[SocketAddr], _: BlockHash) -> Option<Block> {
        None
    }
}

impl Verifier {
    pub(in crate::governance) async fn pilot_verify(
        &mut self,
        source: &SourceData,
        object: &GovernanceObject,
        created: i64,
        expected: Tip,
    ) -> Proof {
        self.history.synthetic_limit = Some(source.blocks[0].header.target());
        self.verify_inner(source, object, created, expected).await
    }
}

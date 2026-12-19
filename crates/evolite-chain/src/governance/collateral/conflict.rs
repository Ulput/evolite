//! A wallet record is only a locator for a potential double spend. Do not
//! release a reservation based on a cached status or an unverified block.

use super::{DEADLINE, Live, REQUEST_TIME, SCANS, Source, Tip, Verifier};
use crate::chain::Chain;
use crate::governance::proposal_fee::ConflictHint;
use dashcore::{Network, OutPoint, Txid};
use tokio::time::timeout;

impl Verifier {
    pub(in crate::governance) async fn conflicting_spend(
        &mut self,
        chain: &Chain,
        tip: Tip,
        hint: ConflictHint,
        fee: Txid,
        inputs: &[OutPoint],
    ) -> bool {
        let Ok(_permit) = SCANS.try_acquire() else {
            return false;
        };
        let source = Live::new(chain, None);
        timeout(DEADLINE, self.conflict_at(&source, tip, hint, fee, inputs))
            .await
            .is_ok_and(|found| found.is_some())
    }

    pub(super) async fn conflict_at(
        &mut self,
        source: &impl Source,
        tip: Tip,
        hint: ConflictHint,
        fee: Txid,
        inputs: &[OutPoint],
    ) -> Option<()> {
        if crate::network::dash() != Network::Testnet
            || hint.txid == fee
            || hint.height == 0
            || hint.height > tip.height
            || inputs.is_empty()
            || inputs.iter().any(OutPoint::is_null)
            || source.current().await? != tip
        {
            return None;
        }
        let anchor = self.at_height(tip, hint.height).await?;
        if anchor.hash != hint.block_hash {
            return None;
        }
        let block = match self.blocks.get(anchor.hash) {
            Some(block) => block,
            None => {
                let body = timeout(REQUEST_TIME, source.block(anchor.hash))
                    .await
                    .ok()??;
                self.blocks.insert(anchor, body)?
            }
        };
        let competing = block.txdata.iter().find(|tx| tx.txid() == hint.txid)?;
        if !competing
            .input
            .iter()
            .any(|input| inputs.contains(&input.previous_output))
            || !self
                .history
                .still_active(&self.directory, tip, anchor)
                .await
            || source.current().await? != tip
        {
            return None;
        }
        Some(())
    }
}

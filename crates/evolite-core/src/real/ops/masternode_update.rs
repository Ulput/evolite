//! Resolve a menu selection through the current wallet and the checked SPV list.
//! The summary can populate a form, but cannot prove owner or payout terms.

use crate::real::Real;
use evolite_api::{
    MasternodeKind,
    masternode_update::{Current, selected},
};

impl Real {
    pub(in crate::real) async fn read_masternode_update(&self, pro_tx: &str) -> Option<Current> {
        self.unlocked.as_ref()?;
        let (key, nodes) = self.masternodes.as_ref()?;
        let node = selected(crate::network::current(), nodes, pro_tx)?;
        let stage = self.chain.status().masternodes.filter(|s| s.done)?;
        if Some(stage.height) != key.0 {
            return None;
        }
        let manager = self.chain.manager().await.ok()?;
        let list = manager.spv().masternode_list_summaries().await?;
        let row = evolite_chain::protx::listed_node(&list, pro_tx.parse().ok()?).ok()?;
        if row.is_evonode != (node.kind == MasternodeKind::Evonode)
            || row.is_valid != (node.status == evolite_api::MasternodeStatus::Active)
            || row.service_address.map(|s| s.to_string()) != node.service
            || self.chain.status().masternodes.filter(|s| s.done)?.height != stage.height
        {
            return None;
        }
        let operator = (row.operator_public_key != [0; 48]).then_some(row.operator_public_key);
        Some(Current {
            kind: node.kind,
            service: node.service.clone(),
            operator,
            voting: Some(row.voting_key_id),
        })
    }
}

use crate::real::*;

impl Real {
    pub(in crate::real) async fn registration_collateral(
        &self,
        kind: evolite_api::MasternodeKind,
    ) -> Result<Vec<String>, CoreError> {
        let active = self.unlocked.as_ref().ok_or(CoreError::NotSynced)?;
        let wallet = loaded(&self.chain, &active.id).await?;
        let read = self
            .chain
            .masternodes(&wallet, &self.typed_voting_hashes())
            .await;
        if !read.list_loaded {
            return Err(CoreError::NotSynced);
        }
        let claimed = evolite_chain::chain::held_collateral(&read.nodes);
        self.chain
            .registration_outpoints(&wallet, kind, &claimed)
            .await
            .ok_or(CoreError::NotSynced)
    }
}

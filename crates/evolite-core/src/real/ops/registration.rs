use crate::real::*;

impl Real {
    pub(in crate::real) async fn registration_collateral(
        &self,
        kind: evolite_api::MasternodeKind,
    ) -> Result<Vec<String>, CoreError> {
        let active = self.unlocked.as_ref().ok_or(CoreError::NotSynced)?;
        let wallet = loaded(&self.chain, &active.id).await?;
        self.chain
            .registration_outpoints(&wallet, kind)
            .await
            .ok_or(CoreError::NotSynced)
    }
}

use crate::real::*;

impl Real {
    pub(in crate::real) async fn registration_collateral(
        &self,
        kind: evolite_api::MasternodeKind,
    ) -> Result<Vec<String>, CoreError> {
        if !evolite_api::features::on(
            evolite_api::features::Feature::MasternodeRegistration,
            crate::network::current(),
        ) {
            return Err(CoreError::NotAvailable(
                tr!("View only: a node cannot be registered or its keys changed here.").into(),
            ));
        }
        let active = self.unlocked.as_ref().ok_or(CoreError::NotSynced)?;
        let wallet = loaded(&self.chain, &active.id).await?;
        self.chain
            .registration_outpoints(&wallet, kind)
            .await
            .map_err(|error| match error {
                evolite_chain::registration::CollateralLookupError::NotSynced => {
                    CoreError::NotSynced
                }
                evolite_chain::registration::CollateralLookupError::IncompleteHistory => {
                    CoreError::NotAvailable(
                        tr!("The wallet has insufficient data to verify collateral availability.")
                            .into(),
                    )
                }
            })
    }
}

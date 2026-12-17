use crate::real::*;
use dpp::platform_value::string_encoding::Encoding;
use evolite_chain::chain::{RewardWithdrawalError, RewardWithdrawalOutcome};

fn refused(error: RewardWithdrawalError) -> CoreError {
    match error {
        RewardWithdrawalError::InvalidDestination => CoreError::BadAddress,
        RewardWithdrawalError::InvalidAmount => CoreError::BadAmount,
        RewardWithdrawalError::InsufficientBalance => CoreError::NotEnough,
        RewardWithdrawalError::AlreadyPending => CoreError::Unclear,
        RewardWithdrawalError::Unavailable => CoreError::NotSynced,
        RewardWithdrawalError::UnverifiedPayout => CoreError::NotAvailable(
            tr!("The payout address for this EvoNode could not be verified yet.").into(),
        ),
        RewardWithdrawalError::MissingPayoutKey => CoreError::NotAvailable(
            tr!("No verified payout key is available for this EvoNode.").into(),
        ),
        RewardWithdrawalError::NetworkDisabled => CoreError::NotAvailable(
            tr!("Reward withdrawals are unavailable on this network.").into(),
        ),
        RewardWithdrawalError::Persistence => {
            CoreError::NotAvailable(tr!("Could not read or save the withdrawal record.").into())
        }
        RewardWithdrawalError::SignatureFailed => {
            CoreError::NotAvailable(tr!("The withdrawal could not be signed.").into())
        }
    }
}

impl Real {
    pub(in crate::real) fn read_masternode_rewards(
        &mut self,
        ask: u64,
        pro_tx: String,
        retry_failed_scan: bool,
        cancelled: evolite_api::read_cancellation::Receiver<()>,
    ) {
        let open = self
            .unlocked
            .as_ref()
            .map(|open| (open.id, open.meta.wallet_id.clone()));
        let typed = self.typed_voting_hashes();
        let path = self.paths.masternode_rewards.clone();
        let chain = self.chain.clone();
        self.answer_later("task:read_masternode_rewards", async move {
            let read = async {
                let (id, vault_id) = open.ok_or(CoreError::WrongPassword)?;
                let owner = Identifier::from_string(&pro_tx, Encoding::Hex)
                    .map_err(|_| refused(RewardWithdrawalError::UnverifiedPayout))?;
                let wallet = loaded(&chain, &id).await?;
                chain
                    .masternode_rewards(&path, wallet, owner, retry_failed_scan, &typed, &vault_id)
                    .await
                    .map_err(refused)
            };
            let result = tokio::select! {
                biased;
                _ = cancelled => Err(CoreError::NotSynced),
                result = read => result,
            };
            Event::MasternodeRewards {
                ask,
                pro_tx,
                result,
            }
        });
    }

    pub(in crate::real) fn withdraw_rewards(
        &mut self,
        pro_tx: String,
        amount: Duffs,
        to: String,
        review: Option<evolite_api::RewardReview>,
    ) -> Result<(), CoreError> {
        let credits = super::pool::positive_credits(amount)?;
        let owner = Identifier::from_string(&pro_tx, Encoding::Hex)
            .map_err(|_| refused(RewardWithdrawalError::UnverifiedPayout))?;
        let open = self.unlocked.as_ref().ok_or(CoreError::WrongPassword)?;
        let id = open.id;
        let keys = open.keys.clone().ok_or(CoreError::WrongPassword)?;
        let path = self.paths.masternode_rewards.clone();
        let chain = self.chain.clone();
        let ask = self.spend_ask;
        self.answer_later("task:withdraw_rewards", async move {
            let mut document_id = None;
            let result = async {
                let wallet = loaded(&chain, &id).await?;
                let (id, outcome) = chain
                    .withdraw_rewards(&path, wallet, &keys, owner, credits, &to, review)
                    .await
                    .map_err(refused)?;
                document_id = Some(id);
                match outcome {
                    RewardWithdrawalOutcome::Submitted(status) => Ok(status.shown()),
                    RewardWithdrawalOutcome::Unclear => Err(CoreError::Unclear),
                }
            }
            .await;
            Event::RewardWithdrawalResult {
                result,
                ask,
                document_id,
            }
        });
        Ok(())
    }
}

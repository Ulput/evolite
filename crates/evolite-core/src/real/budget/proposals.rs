//! Proposal preview, optional RPC and recovery never receive the wallet signing keys.
use super::*;

impl Real {
    pub(in crate::real) async fn check_budget_proposal(
        &mut self,
        draft: &ProposalDraft,
        ticket: &BudgetId,
    ) -> Result<(), CoreError> {
        self.finish_budget_job().await;
        gate(Feature::BudgetProposal)?;
        let id = self.unlocked.as_ref().ok_or_else(locked)?.id;
        // A ticket cannot survive a restart, a lock or a different preview.
        let preview = self
            .budget
            .last
            .proposal_creation
            .draft
            .as_ref()
            .and_then(|saved| saved.preview_state.as_ref());
        if !preview.is_some_and(|p| {
            p.ready && p.fields == *draft && p.ticket.as_deref() == Some(ticket.as_str())
        }) {
            return Err(CoreError::BudgetProposal(BudgetProposalError::Changed));
        }
        let mut service = self.budget_service(Feature::BudgetProposal)?;
        let wallet = loaded(&self.chain, &id).await?;
        let result = service
            .check_proposal_plan(&self.chain, &wallet, draft, ticket)
            .await;
        self.budget.last = service.snapshot();
        result
    }

    pub(super) fn proposal_command(&mut self, command: Command) -> Reply {
        let service = self.budget_service(Feature::BudgetProposal);
        let id = self.unlocked.as_ref().map(|open| open.id);
        let chain = self.chain.clone();
        let event = match command {
            Command::BudgetProposalPreview { ask, draft } => {
                let mut service = match service {
                    Ok(service) => service,
                    Err(error) => {
                        return Some(Event::BudgetProposalPreviewed {
                            ask,
                            result: Err(error),
                        });
                    }
                };
                self.budget.schedule(Request::Preview(ask), async move {
                    let result = async {
                        let wallet = loaded(&chain, &id.ok_or_else(locked)?).await?;
                        service.budget_preview(&chain, &wallet, draft).await
                    }
                    .await;
                    Ok(Some(Event::BudgetProposalPreviewed { ask, result }))
                });
                return None;
            }
            Command::BudgetProposalRetry { ask, hash } => {
                let mut service = match service {
                    Ok(service) => service,
                    Err(error) => {
                        return Some(Event::BudgetProposalRetried {
                            ask,
                            hash,
                            result: Err(error),
                        });
                    }
                };
                self.budget
                    .schedule(Request::Retry(ask, hash.clone()), async move {
                        let result = async {
                            let wallet = loaded(&chain, &id.ok_or_else(locked)?).await?;
                            service.retry_proposal(&chain, &wallet, &hash).await
                        }
                        .await;
                        Ok(Some(Event::BudgetProposalRetried { ask, hash, result }))
                    });
                return None;
            }
            Command::BudgetProposalDiscardDraft { draft_id } => Event::Done {
                what: DoneWhat::BudgetProposalDraft,
                result: service.and_then(|mut s| s.discard_proposal_draft(&draft_id)),
                ask: None,
            },
            Command::BudgetProposalSetSubmitConfig { ask, config } => {
                let result = service.and_then(|mut s| s.set_submit_config(config));
                Event::BudgetProposalConfigSaved { ask, result }
            }
            Command::BudgetProposalCheckRpc { ask } => {
                let mut service = match service {
                    Ok(service) => service,
                    Err(error) => {
                        return Some(Event::BudgetProposalRpcChecked {
                            ask,
                            result: Err(error),
                        });
                    }
                };
                self.budget.schedule(Request::CheckRpc(ask), async move {
                    let result = service.check_proposal_rpc().await;
                    Ok(Some(Event::BudgetProposalRpcChecked { ask, result }))
                });
                return None;
            }
            _ => unreachable!("only proposal commands reach this handler"),
        };
        self.budget.publish();
        Some(event)
    }

    /// Called only by the serialized spend dispatcher after the counted password check.
    pub(in crate::real) async fn create_budget_proposal(
        &mut self,
        draft: ProposalDraft,
        ticket: BudgetId,
    ) -> Result<(), CoreError> {
        self.finish_budget_job().await;
        let mut service = self.budget_service(Feature::BudgetProposal)?;
        let open = self.unlocked.as_ref().ok_or_else(locked)?;
        let wallet = loaded(&self.chain, &open.id).await?;
        let keys = open.keys.as_ref().ok_or_else(locked)?;
        let result = service
            .create_proposal(&self.chain, &wallet, keys, draft, ticket.into_inner())
            .await;
        self.budget.last = service.snapshot();
        // An uncertain relay still needs observation. That path has no signing credentials.
        self.budget.next = Some(Instant::now() + Duration::from_secs(30));
        let prepared = result?;
        // The signed bytes and input reservations are durable. Keep the network wait
        // out of the spend dispatcher so a lock can cancel it without waiting for peers.
        let ask = self.spend_ask;
        let chain = self.chain.clone();
        self.budget.schedule(Request::Broadcast(ask), async move {
            let result = service.broadcast_prepared(&chain, &wallet, prepared).await;
            Ok(Some(Event::Done {
                what: DoneWhat::BudgetProposal,
                ask,
                result,
            }))
        });
        Ok(())
    }
}

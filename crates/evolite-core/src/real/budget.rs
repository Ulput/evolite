//! A governance session belongs to exactly one unlock. Peer I/O must not delay a lock.
use super::*;
use evolite_api::features::{self, Feature};
use evolite_chain::governance::GovernanceService;
use tokio::sync::{Mutex, OwnedMutexGuard};
use tokio::task::JoinHandle;
use tokio::time::Instant;

type Service = OwnedMutexGuard<GovernanceService>;
type Reply = Option<Event>;
type JobResult = Result<Reply, BudgetError>;

enum Request {
    Read,
    Recover,
    VotePreview(u64),
    Vote(u64),
    Preview(u64),
    Broadcast(Option<u64>),
    Retry(u64, BudgetId),
    CheckRpc(u64),
}

impl Request {
    fn interrupted(self) -> Reply {
        let error = CoreError::Budget(BudgetError::Unavailable);
        Some(match self {
            Self::Read | Self::Recover => return None,
            Self::VotePreview(ask) => Event::BudgetVotePreviewed {
                ask,
                result: Err(error),
            },
            Self::Vote(ask) => Event::BudgetVoteResult {
                ask,
                result: Err(CoreError::Unclear),
            },
            Self::Preview(ask) => Event::BudgetProposalPreviewed {
                ask,
                result: Err(error),
            },
            Self::Broadcast(ask) => Event::Done {
                what: DoneWhat::BudgetProposal,
                ask,
                result: Err(CoreError::Unclear),
            },
            Self::Retry(ask, hash) => Event::BudgetProposalRetried {
                ask,
                hash,
                result: Err(CoreError::Unclear),
            },
            Self::CheckRpc(ask) => Event::BudgetProposalRpcChecked {
                ask,
                result: Err(error),
            },
        })
    }
}

#[derive(Default)]
pub(super) struct Session {
    service: Option<Arc<Mutex<GovernanceService>>>,
    task: Option<(Request, JoinHandle<JobResult>)>,
    last: CoreBudget,
    next: Option<Instant>,
    checked_recovery: bool,
    revoke_plan: bool,
    recovery_retry: Option<Instant>,
    queued_read: Option<(Option<BudgetId>, bool)>,
}

impl Session {
    pub(super) fn view(&self) -> CoreBudget {
        self.last.clone()
    }

    pub(super) async fn stop(&mut self) {
        if let Some((_, task)) = self.task.take() {
            task.abort();
            let _ = task.await;
        }
        *self = Self::default();
    }

    fn fail(&mut self, error: BudgetError) {
        self.last = CoreBudget {
            status: if error == BudgetError::Disabled {
                CoreBudgetStatus::Disabled
            } else {
                CoreBudgetStatus::Unavailable
            },
            last_error: Some(error),
            ..CoreBudget::default()
        };
    }

    fn publish(&mut self) {
        if let Some(service) = &self.service
            && let Ok(service) = service.try_lock()
        {
            self.last = service.snapshot();
            if self.revoke_plan {
                self.last.my_nodes.clear();
            }
        }
    }

    fn schedule(
        &mut self,
        request: Request,
        work: impl Future<Output = JobResult> + Send + 'static,
    ) {
        debug_assert!(self.task.is_none());
        self.task = Some((request, tokio::spawn(work)));
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if let Some((_, task)) = &self.task {
            task.abort();
        }
    }
}

fn enabled(feature: Feature) -> bool {
    features::on(feature, crate::network::current())
}

fn gate(feature: Feature) -> Result<(), CoreError> {
    if !enabled(Feature::GovernanceRead) || !enabled(feature) {
        return Err(if feature == Feature::BudgetProposal {
            CoreError::BudgetProposal(BudgetProposalError::DisabledOnMainnet)
        } else {
            CoreError::Budget(BudgetError::Disabled)
        });
    }
    Ok(())
}

impl Real {
    fn budget_service(&mut self, feature: Feature) -> Result<Service, CoreError> {
        gate(feature)?;
        let open = self.unlocked.as_ref().ok_or_else(locked)?;
        if self.budget.task.is_some() {
            return Err(busy(feature));
        }
        if self.budget.service.is_none() {
            let service =
                GovernanceService::open(&self.paths.root, crate::network::dash(), &hex(&open.id))?;
            self.budget.service = Some(Arc::new(Mutex::new(service)));
        }
        let service = self
            .budget
            .service
            .as_ref()
            .ok_or(CoreError::Budget(BudgetError::Unavailable))?;
        let mut service = service
            .clone()
            .try_lock_owned()
            .map_err(|_| busy(feature))?;
        if std::mem::take(&mut self.budget.revoke_plan) {
            service.invalidate_plan();
        }
        Ok(service)
    }

    /// A pending ballot may already own a typed key while waiting on a peer.
    /// Join it before removing that key. A journaled send can still be observed.
    pub(super) async fn revoke_budget_voter(&mut self, address: &str) {
        if !self
            .typed_voting_hashes()
            .into_iter()
            .any(|hash| evolite_chain::voting::address_of(hash, crate::network::dash()) == address)
        {
            return;
        }
        self.budget.revoke_plan = true;
        self.budget.last.my_nodes.clear();
        if self.budget.service.is_some() {
            self.budget.queued_read = Some((None, false));
        }
        if !matches!(
            self.budget.task.as_ref(),
            Some((Request::Vote(_) | Request::VotePreview(_), _))
        ) {
            return;
        }
        let Some((request, task)) = self.budget.task.take() else {
            return;
        };
        task.abort();
        let event = match task.await {
            Ok(Ok(reply)) => reply,
            _ => {
                // Do not reuse a session with an interrupted wire exchange.
                self.budget.service = None;
                request.interrupted()
            }
        };
        if let Some(event) = event {
            let _ = self.out.send(event);
        }
    }

    fn budget_nodes(&self) -> Vec<Masternode> {
        self.masternodes
            .as_ref()
            .map_or_else(Vec::new, |(_, rows)| rows.clone())
    }

    fn refresh_budget(&mut self, proposal: Option<BudgetId>, retry: bool) {
        if self.budget.task.is_some() {
            // Coalesce refreshes while another request owns the session. A screen
            // opened during payment recovery must still get its initial read.
            if retry || self.budget.queued_read.is_none() {
                self.budget.queued_read = Some((proposal, retry));
            }
            return;
        }
        let mut service = match self.budget_service(Feature::GovernanceRead) {
            Ok(service) => service,
            Err(error) => {
                if self.unlocked.is_some() {
                    self.budget.fail(read_error(error));
                }
                return;
            }
        };
        let Some(id) = self.unlocked.as_ref().map(|open| open.id) else {
            return;
        };
        let nodes = self.budget_nodes();
        let chain = self.chain.clone();
        let creation = enabled(Feature::BudgetProposal);
        self.budget.checked_recovery = true;
        // A regular read includes the bounded history reconciliation pass.
        self.budget.recovery_retry = None;
        self.budget.last.status = CoreBudgetStatus::Syncing;
        self.budget.next = None;
        self.budget.schedule(Request::Read, async move {
            let read = service
                .refresh(&chain, &nodes, proposal.as_deref(), retry)
                .await;
            if creation {
                if retry {
                    service.request_proposal_recheck();
                }
                let result = match loaded(&chain, &id).await {
                    Ok(wallet) => service.refresh_proposals(&chain, &wallet).await,
                    Err(error) => Err(error),
                };
                if matches!(
                    result,
                    Err(CoreError::BudgetProposal(BudgetProposalError::Storage))
                ) {
                    return Err(BudgetError::Storage);
                }
            }
            if let Err(error) = read
                && service.snapshot().last_error.is_none()
            {
                return Err(read_error(error));
            }
            Ok(None)
        });
    }

    async fn finish_budget_job(&mut self) {
        if !self
            .budget
            .task
            .as_ref()
            .is_some_and(|(_, task)| task.is_finished())
        {
            return;
        }
        let Some((request, task)) = self.budget.task.take() else {
            return;
        };
        if matches!(request, Request::Read) {
            self.budget.next = Some(Instant::now() + Duration::from_secs(60));
        }
        match task.await {
            Ok(Ok(event)) => {
                if matches!(request, Request::Recover) {
                    // This wallet has only historical payments. Recheck changes to
                    // the verified chain without starting a governance peer session.
                    self.budget.recovery_retry = Some(Instant::now() + Duration::from_secs(30));
                }
                self.budget.publish();
                if let Some(event) = event {
                    let _ = self.out.send(event);
                }
            }
            Ok(Err(BudgetError::Syncing | BudgetError::Unavailable))
                if matches!(request, Request::Recover) =>
            {
                self.budget.recovery_retry = Some(Instant::now() + Duration::from_secs(30));
            }
            Ok(Err(error)) => self.budget.fail(error),
            Err(_) => {
                self.budget.service = None;
                self.budget.fail(BudgetError::Unavailable);
                if let Some(event) = request.interrupted() {
                    let _ = self.out.send(event);
                }
            }
        }
        self.dirty.store(true, Ordering::Relaxed);
    }

    pub(super) async fn budget_tick(&mut self) {
        self.finish_budget_job().await;
        if self.unlocked.is_none() || !self.chain.running() || self.budget.task.is_some() {
            return;
        }
        if let Some((proposal, retry)) = self.budget.queued_read.take() {
            self.refresh_budget(proposal, retry);
            return;
        }
        if self
            .budget
            .recovery_retry
            .is_some_and(|at| at <= Instant::now())
        {
            self.budget.recovery_retry = None;
            self.budget.checked_recovery = false;
        }
        if !self.budget.checked_recovery && enabled(Feature::GovernanceRead) {
            self.budget.checked_recovery = true;
            // Do not create a cache or contact governance peers for a first-time user.
            let file = self
                .paths
                .root
                .join(format!("governance-{}.sqlite", crate::network::name()));
            let pending = match file.try_exists() {
                Ok(false) => Ok(false),
                Ok(true) => self.resume_budget(),
                Err(_) => Err(CoreError::Budget(BudgetError::Storage)),
            };
            match pending {
                Ok(true) => self.budget.next = Some(Instant::now()),
                Ok(false) => return,
                Err(_) => {
                    self.budget.fail(BudgetError::Storage);
                    self.dirty.store(true, Ordering::Relaxed);
                }
            }
        }
        if self.budget.next.is_some_and(|at| at <= Instant::now()) {
            self.refresh_budget(None, false);
        }
    }

    fn resume_budget(&mut self) -> Result<bool, CoreError> {
        let mut service = self.budget_service(Feature::GovernanceRead)?;
        let creation = enabled(Feature::BudgetProposal);
        if (enabled(Feature::GovernanceVote) && service.has_pending_votes()?)
            || (creation && service.has_pending_proposals()?)
        {
            return Ok(true);
        }
        if creation && service.has_proposal_recovery_work()? {
            let id = self.unlocked.as_ref().ok_or_else(locked)?.id;
            let chain = self.chain.clone();
            self.budget.schedule(Request::Recover, async move {
                let wallet = loaded(&chain, &id).await.map_err(read_error)?;
                service
                    .recover_proposal_payments(&chain, &wallet)
                    .await
                    .map_err(read_error)?;
                Ok(None)
            });
        }
        Ok(false)
    }

    pub(super) async fn budget_command(&mut self, command: Command) -> Reply {
        self.finish_budget_job().await;
        match command {
            Command::BudgetRead { refresh, .. } => {
                if refresh || !matches!(self.budget.last.status, CoreBudgetStatus::Ready) {
                    self.refresh_budget(None, refresh);
                }
                None
            }
            Command::BudgetRefresh {
                proposal,
                retry_failed_proofs,
                ..
            } => {
                self.refresh_budget(proposal, retry_failed_proofs);
                None
            }
            Command::BudgetStop { .. } => {
                self.budget.stop().await;
                self.budget.checked_recovery = true;
                None
            }
            Command::BudgetVotePreview {
                ask,
                proposal,
                outcome,
                nodes,
            } => {
                let mut service = match self.budget_service(Feature::GovernanceVote) {
                    Ok(service) => service,
                    Err(error) => {
                        return Some(Event::BudgetVotePreviewed {
                            ask,
                            result: Err(error),
                        });
                    }
                };
                let chain = self.chain.clone();
                let rows = self.budget_nodes();
                self.budget.schedule(Request::VotePreview(ask), async move {
                    let selected: Vec<_> = nodes.into_iter().map(BudgetId::into_inner).collect();
                    let result = service
                        .prepare_vote(&chain, &rows, &proposal, outcome, &selected)
                        .await;
                    Ok(Some(Event::BudgetVotePreviewed { ask, result }))
                });
                None
            }
            Command::BudgetVote {
                ask,
                plan,
                password,
            } => self
                .cast_budget_vote(ask, plan, password)
                .await
                .err()
                .map(|error| Event::BudgetVoteResult {
                    ask,
                    result: Err(error),
                }),
            other => self.proposal_command(other),
        }
    }

    async fn cast_budget_vote(
        &mut self,
        ask: u64,
        plan: BudgetId,
        password: Password,
    ) -> Result<(), CoreError> {
        let mut service = self.budget_service(Feature::GovernanceVote)?;
        let selected = service.planned_nodes(&plan)?;
        let permit = self
            .vote_batch
            .clone()
            .try_lock_owned()
            .map_err(|_| CoreError::Budget(BudgetError::InFlight))?;
        let signers = match self.voting_signers(&password, &selected).await {
            Ok(keys) => keys,
            Err(error) => {
                service.invalidate_plan();
                return Err(error);
            }
        };
        drop(password);
        let chain = self.chain.clone();
        let rows = self.budget_nodes();
        self.budget.schedule(Request::Vote(ask), async move {
            let _permit = permit;
            let result = service.cast_vote(&chain, &rows, &plan, signers).await;
            Ok(Some(Event::BudgetVoteResult { ask, result }))
        });
        Ok(())
    }
}

fn busy(feature: Feature) -> CoreError {
    if feature == Feature::BudgetProposal {
        CoreError::BudgetProposal(BudgetProposalError::InFlight)
    } else {
        CoreError::Budget(BudgetError::InFlight)
    }
}

fn read_error(error: CoreError) -> BudgetError {
    match error {
        CoreError::BudgetProposal(BudgetProposalError::Storage) => BudgetError::Storage,
        CoreError::Budget(reason) => reason,
        CoreError::NotSynced | CoreError::BudgetProposal(BudgetProposalError::NotSynced) => {
            BudgetError::Syncing
        }
        _ => BudgetError::Unavailable,
    }
}

mod proposals;

#[cfg(test)]
mod tests {
    use super::*;
    use platform_wallet::masternode::MasternodeListSummary;

    async fn voting_key_fixture(name: &str) -> (Real, Password, [u8; 20]) {
        let mut core = crate::real::tests::core_with_vault(name, "pw");
        core.unlock(&Password::new("pw".to_owned())).await.unwrap();
        let network = crate::network::dash();
        let keys = core.unlocked.as_ref().unwrap().keys.as_ref().unwrap();
        let key = evolite_chain::voting::phrase_voting_key(keys, network, 0).unwrap();
        let wif = evolite_chain::voting::wif_of(&key, network).unwrap();
        (core, Password::new(wif.to_string()), key.hash)
    }

    fn listed_node(id: u8, voting_key_id: [u8; 20]) -> MasternodeListSummary {
        MasternodeListSummary {
            pro_tx_hash: [id; 32],
            service_address: None,
            platform_http_port: None,
            operator_public_key: [0; 48],
            voting_key_id,
            platform_node_id: None,
            is_valid: true,
            is_evonode: false,
            has_extended_net_info: false,
        }
    }

    async fn voter(name: &str) -> (Real, String) {
        let (mut core, supplied, hash) = voting_key_fixture(name).await;
        core.add_voting_key_from_list(&supplied, hash, Some(&[listed_node(1, hash)]))
            .unwrap();
        (
            core,
            evolite_chain::voting::address_of(hash, crate::network::dash()),
        )
    }

    #[tokio::test]
    async fn add_voting_key_requires_a_matching_node_before_storage() {
        let (mut core, supplied, hash) = voting_key_fixture("voting-key-match").await;
        // The offline core has no chain manager yet.
        let (reply, _) = core
            .handle(Command::AddVotingKey {
                wif: supplied.clone(),
            })
            .await;
        assert!(matches!(
            reply,
            Some(Event::VotingKeyChanged(Err(VotingKeyError::ListLoading)))
        ));
        assert!(core.typed_voting_hashes().is_empty());

        let list = [listed_node(1, [0x33; 20]), listed_node(2, hash)];
        for (rows, error) in [
            (None, VotingKeyError::ListLoading),
            (Some(&list[..0]), VotingKeyError::NoNode),
            (Some(&list[..1]), VotingKeyError::NoNode),
        ] {
            assert_eq!(
                core.add_voting_key_from_list(&supplied, hash, rows),
                Err(error)
            );
            assert!(core.typed_voting_hashes().is_empty());
        }
        assert_eq!(
            core.add_voting_key_from_list(&supplied, hash, Some(&list)),
            Ok(())
        );
        assert_eq!(
            core.add_voting_key_from_list(&supplied, hash, Some(&list)),
            Err(VotingKeyError::AlreadyAdded)
        );
        assert_eq!(core.typed_voting_hashes(), [hash].into_iter().collect());
    }

    #[tokio::test]
    async fn voting_rows_keep_the_voting_key_until_explicit_removal() {
        use evolite_demo::scenario::{Scenario, State};

        let (mut core, address) = voter("voting-key-rows").await;
        let mut nodes = Scenario {
            state: &[State::Masternodes { statuses: false }],
            ..Default::default()
        }
        .snapshot(0)
        .wallet
        .unwrap()
        .masternodes;
        nodes[0].voting_key = core.typed_voting_hashes().into_iter().next();
        let row = |nodes| VotingKeyRow {
            address: address.clone(),
            nodes,
        };
        core.voting_list_loaded = false;
        assert_eq!(core.voting_rows(&nodes), [row(None)]);
        core.voting_list_loaded = true;
        assert_eq!(core.voting_rows(&nodes), [row(Some(1))]);
        nodes.remove(0);
        assert_eq!(core.voting_rows(&nodes), [row(Some(0))]);
        assert_eq!(core.typed_voting_hashes().len(), 1);

        let (reply, _) = core.handle(Command::RemoveVotingKey { address }).await;
        assert!(matches!(reply, Some(Event::VotingKeyChanged(Ok(())))));
        assert!(core.typed_voting_hashes().is_empty());
        assert!(core.voting_rows(&nodes).is_empty());
    }

    #[tokio::test]
    async fn removing_a_voting_key_joins_a_delayed_ballot_before_deleting_it() {
        let (mut core, address) = voter("delayed-ballot").await;
        let (out, events) = std::sync::mpsc::channel();
        core.out = out;
        let permit = core.vote_batch.clone().try_lock_owned().unwrap();
        let (start, started) = tokio::sync::oneshot::channel();
        let (release, wait) = tokio::sync::oneshot::channel();
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = calls.clone();
        core.budget.schedule(Request::Vote(65), async move {
            let _permit = permit;
            start.send(()).unwrap();
            if wait.await.is_ok() {
                count.fetch_add(1, Ordering::SeqCst);
            }
            Ok(None)
        });
        started.await.unwrap();
        core.handle(Command::RemoveVotingKey {
            address: "missing".into(),
        })
        .await;
        assert!(core.vote_batch.try_lock().is_err());
        let (reply, _) = core.handle(Command::RemoveVotingKey { address }).await;
        assert!(matches!(reply, Some(Event::VotingKeyChanged(Ok(())))));
        assert!(core.typed_voting_hashes().is_empty());
        assert!(core.vote_batch.try_lock().is_ok());
        assert!(release.send(()).is_err());
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert!(matches!(
            events.try_recv(),
            Ok(Event::BudgetVoteResult {
                ask: 65,
                result: Err(CoreError::Unclear)
            })
        ));
        assert!(core.budget.revoke_plan);
    }

    #[tokio::test]
    async fn a_finished_vote_error_is_not_replaced_by_a_later_key_removal() {
        let (mut core, address) = voter("completed-ballot").await;
        let (out, events) = std::sync::mpsc::channel();
        core.out = out;
        core.budget.schedule(Request::Vote(66), async {
            Ok(Some(Event::BudgetVoteResult {
                ask: 66,
                result: Err(CoreError::Budget(BudgetError::Changed)),
            }))
        });
        while !core.budget.task.as_ref().unwrap().1.is_finished() {
            tokio::task::yield_now().await;
        }
        let (reply, _) = core.handle(Command::RemoveVotingKey { address }).await;
        assert!(matches!(reply, Some(Event::VotingKeyChanged(Ok(())))));
        assert!(matches!(
            events.try_recv(),
            Ok(Event::BudgetVoteResult {
                ask: 66,
                result: Err(CoreError::Budget(BudgetError::Changed))
            })
        ));
        assert!(events.try_recv().is_err());
    }

    #[tokio::test]
    async fn stopping_a_session_drops_in_flight_work_before_returning() {
        let mut session = Session::default();
        session.last.status = CoreBudgetStatus::Ready;
        session.queued_read = Some((Some("selected".into()), true));
        session.next = Some(Instant::now());
        let (held, released) = tokio::sync::oneshot::channel::<()>();
        session.schedule(Request::Vote(42), async move {
            let _guard = held;
            std::future::pending::<JobResult>().await
        });
        tokio::task::yield_now().await;
        session.stop().await;
        assert!(released.await.is_err());
        assert!(session.task.is_none() && session.next.is_none());
        assert!(session.queued_read.is_none());
        assert_eq!(session.view(), CoreBudget::default());
    }

    #[test]
    fn interrupted_delivery_never_claims_failure_or_success() {
        assert!(matches!(
            Request::Vote(27).interrupted(),
            Some(Event::BudgetVoteResult {
                ask: 27,
                result: Err(CoreError::Unclear)
            })
        ));
        let Some(Event::BudgetProposalRetried {
            ask: 41,
            hash,
            result: Err(CoreError::Unclear),
        }) = Request::Retry(41, "selected".into()).interrupted()
        else {
            panic!("retry lost its correlation");
        };
        assert_eq!(hash.as_str(), "selected");
        assert!(matches!(
            Request::Broadcast(Some(43)).interrupted(),
            Some(Event::Done {
                what: DoneWhat::BudgetProposal,
                ask: Some(43),
                result: Err(CoreError::Unclear),
            })
        ));
        assert!(Request::Read.interrupted().is_none());
        assert!(Request::Recover.interrupted().is_none());
    }

    #[tokio::test]
    async fn locking_cancels_the_first_relay_and_releases_the_session() {
        let mut session = Session::default();
        let service = Arc::new(Mutex::new(()));
        let guard = service.clone().lock_owned().await;
        let (started, waiting) = tokio::sync::oneshot::channel();
        session.schedule(Request::Broadcast(Some(9)), async move {
            let _guard = guard;
            started.send(()).unwrap();
            std::future::pending::<JobResult>().await
        });
        waiting.await.unwrap();
        assert!(service.try_lock().is_err());
        tokio::time::timeout(Duration::from_secs(2), session.stop())
            .await
            .expect("lock waited for relay");
        assert!(service.try_lock().is_ok());
        assert!(session.task.is_none());
    }
}

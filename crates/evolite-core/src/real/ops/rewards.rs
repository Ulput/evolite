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

type Withdrawal = Result<([u8; 32], RewardWithdrawalOutcome), RewardWithdrawalError>;

trait RewardOps: Send + Sync + 'static {
    type Wallet: Send;
    fn load(&self, id: &WalletId) -> impl Future<Output = Result<Self::Wallet, CoreError>> + Send;
    fn read(
        &self,
        path: &std::path::Path,
        wallet: Self::Wallet,
        owner: Identifier,
        retry: bool,
        typed: &std::collections::HashSet<[u8; 20]>,
        vault: &str,
    ) -> impl Future<Output = Result<evolite_api::MasternodeRewards, RewardWithdrawalError>> + Send;
    #[allow(clippy::too_many_arguments, reason = "chain withdrawal API")]
    fn withdraw(
        &self,
        path: &std::path::Path,
        wallet: Self::Wallet,
        keys: &key_wallet::Wallet,
        owner: Identifier,
        credits: u64,
        to: &str,
        review: Option<evolite_api::RewardReview>,
    ) -> impl Future<Output = Withdrawal> + Send;
}

struct RealRewardOps(Arc<Chain>);
impl RewardOps for RealRewardOps {
    type Wallet = Arc<platform_wallet::PlatformWallet>;
    async fn load(&self, id: &WalletId) -> Result<Self::Wallet, CoreError> {
        loaded(&self.0, id).await
    }
    async fn read(
        &self,
        path: &std::path::Path,
        wallet: Self::Wallet,
        owner: Identifier,
        retry: bool,
        typed: &std::collections::HashSet<[u8; 20]>,
        vault: &str,
    ) -> Result<evolite_api::MasternodeRewards, RewardWithdrawalError> {
        self.0
            .masternode_rewards(path, wallet, owner, retry, typed, vault)
            .await
    }
    async fn withdraw(
        &self,
        path: &std::path::Path,
        wallet: Self::Wallet,
        keys: &key_wallet::Wallet,
        owner: Identifier,
        credits: u64,
        to: &str,
        review: Option<evolite_api::RewardReview>,
    ) -> Withdrawal {
        self.0
            .withdraw_rewards(path, wallet, keys, owner, credits, to, review)
            .await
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
        self.read_masternode_rewards_with(
            RealRewardOps(self.chain.clone()),
            ask,
            pro_tx,
            retry_failed_scan,
            cancelled,
        )
    }

    fn read_masternode_rewards_with(
        &mut self,
        ops: impl RewardOps,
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
        self.answer_later("task:read_masternode_rewards", async move {
            let read = async {
                let (id, vault_id) = open.ok_or(CoreError::WrongPassword)?;
                let owner = Identifier::from_string(&pro_tx, Encoding::Hex)
                    .map_err(|_| refused(RewardWithdrawalError::UnverifiedPayout))?;
                let wallet = ops.load(&id).await?;
                ops.read(&path, wallet, owner, retry_failed_scan, &typed, &vault_id)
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
        self.withdraw_rewards_with(
            RealRewardOps(self.chain.clone()),
            pro_tx,
            amount,
            to,
            review,
        )
    }

    fn withdraw_rewards_with(
        &mut self,
        ops: impl RewardOps,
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
        let ask = self.spend_ask;
        self.answer_later("task:withdraw_rewards", async move {
            let mut document_id = None;
            let result = async {
                let wallet = ops.load(&id).await?;
                let (id, outcome) = ops
                    .withdraw(&path, wallet, &keys, owner, credits, &to, review)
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

#[cfg(test)]
mod tests {
    use super::*;
    use RewardWithdrawalError as Error;
    use evolite_api::read_cancellation::channel;

    #[test]
    fn reward_refusals_preserve_the_specific_reason() {
        for (error, expected) in [
            (Error::InvalidDestination, CoreError::BadAddress),
            (Error::InvalidAmount, CoreError::BadAmount),
            (Error::InsufficientBalance, CoreError::NotEnough),
            (Error::AlreadyPending, CoreError::Unclear),
            (Error::Unavailable, CoreError::NotSynced),
            (
                Error::UnverifiedPayout,
                CoreError::NotAvailable(
                    tr!("The payout address for this EvoNode could not be verified yet.").into(),
                ),
            ),
            (
                Error::MissingPayoutKey,
                CoreError::NotAvailable(
                    tr!("No verified payout key is available for this EvoNode.").into(),
                ),
            ),
            (
                Error::NetworkDisabled,
                CoreError::NotAvailable(
                    tr!("Reward withdrawals are unavailable on this network.").into(),
                ),
            ),
            (
                Error::Persistence,
                CoreError::NotAvailable(
                    tr!("Could not read or save the withdrawal record.").into(),
                ),
            ),
            (
                Error::SignatureFailed,
                CoreError::NotAvailable(tr!("The withdrawal could not be signed.").into()),
            ),
        ] {
            assert_eq!(refused(error), expected);
        }
    }

    fn opened() -> (tempfile::TempDir, Real, Receiver<Event>) {
        let dir = tempfile::tempdir().unwrap();
        let (out, rx) = std::sync::mpsc::channel();
        let mut core = Real::new(dir.path().into(), "0000beef".into(), out, Arc::new(|| {}));
        core.unlocked = Some(Unlocked {
            id: [3; 32],
            keys: Some(keys_from(&[31; 64]).unwrap()),
            seed: None,
            passphrase: false,
            meta: VaultMeta {
                network: network().into(),
                wallet_id: "03".repeat(32),
                birth_height: 0,
                word_count: 12,
                created_at: 0,
            },
        });
        (dir, core, rx)
    }

    async fn next(rx: &Receiver<Event>) -> Event {
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if let Ok(event) = rx.try_recv() {
                    return event;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("reward event")
    }

    fn review() -> RewardReview {
        RewardReview {
            owner: [2; 32],
            block_hash: [4; 32],
            core_height: 14,
            transfer_key_id: 7,
            payout_hash: [5; 20],
            balance_credits: 50000,
        }
    }

    enum Ops {
        NoLoad,
        LoadError,
        Pending(Arc<tokio::sync::Notify>),
        Read(Result<MasternodeRewards, Error>),
        Send(Withdrawal),
    }
    impl RewardOps for (PathBuf, Ops) {
        type Wallet = WalletId;
        async fn load(&self, id: &WalletId) -> Result<WalletId, CoreError> {
            assert_eq!(id, &[3; 32]);
            match &self.1 {
                Ops::NoLoad => panic!("early refusal must not load a wallet"),
                Ops::LoadError => Err(CoreError::NotSynced),
                Ops::Pending(signal) => {
                    signal.notify_one();
                    std::future::pending().await
                }
                _ => Ok(*id),
            }
        }
        async fn read(
            &self,
            path: &std::path::Path,
            wallet: WalletId,
            owner: Identifier,
            retry: bool,
            typed: &std::collections::HashSet<[u8; 20]>,
            vault: &str,
        ) -> Result<MasternodeRewards, Error> {
            assert_eq!(path, self.0);
            assert_eq!(wallet, [3; 32]);
            assert_eq!(owner, Identifier::new([2; 32]));
            assert!(retry && typed.is_empty());
            assert_eq!(vault, "03".repeat(32));
            let Ops::Read(answer) = &self.1 else {
                panic!("unexpected read")
            };
            answer.clone()
        }
        async fn withdraw(
            &self,
            path: &std::path::Path,
            wallet: WalletId,
            _keys: &key_wallet::Wallet,
            owner: Identifier,
            credits: u64,
            to: &str,
            approved: Option<RewardReview>,
        ) -> Withdrawal {
            assert_eq!(path, self.0);
            assert_eq!(wallet, [3; 32]);
            assert_eq!(owner, Identifier::new([2; 32]));
            assert_eq!(
                (credits, to, approved),
                (42000, "destination", Some(review()))
            );
            let Ops::Send(answer) = &self.1 else {
                panic!("unexpected withdrawal")
            };
            *answer
        }
    }

    #[tokio::test]
    async fn reward_read_cancellation_wins_even_against_a_ready_result() {
        let (_dir, mut core, rx) = opened();
        let path = core.paths.masternode_rewards.clone();
        let owner = "02".repeat(32);
        let rewards = MasternodeRewards {
            access: RewardAccess::Ready(review()),
            balance_credits: 50000,
            core_fee_duffs: 1,
            minimum_duffs: 10,
            maximum_duffs: 45,
            pending: false,
            history: vec![],
            history_complete: true,
        };
        for (pro_tx, ops, cancel, expected) in [
            (
                owner.clone(),
                Ops::Read(Ok(rewards.clone())),
                false,
                Ok(rewards),
            ),
            (
                owner.clone(),
                Ops::Read(Err(Error::NetworkDisabled)),
                false,
                Err(refused(Error::NetworkDisabled)),
            ),
            (
                owner.clone(),
                Ops::LoadError,
                false,
                Err(CoreError::NotSynced),
            ),
            (
                "bad".into(),
                Ops::NoLoad,
                false,
                Err(refused(Error::UnverifiedPayout)),
            ),
            (owner.clone(), Ops::NoLoad, true, Err(CoreError::NotSynced)),
        ] {
            let (stop, cancelled) = channel();
            let _keep_open = if cancel {
                stop.send(()).unwrap();
                None
            } else {
                Some(stop)
            };
            core.read_masternode_rewards_with(
                (path.clone(), ops),
                17,
                pro_tx.clone(),
                true,
                cancelled,
            );
            let Event::MasternodeRewards {
                ask,
                pro_tx: actual,
                result,
            } = next(&rx).await
            else {
                panic!("read")
            };
            assert_eq!((ask, actual, result), (17, pro_tx, expected));
        }
        let (stop, cancelled) = channel();
        let signal = Arc::new(tokio::sync::Notify::new());
        core.read_masternode_rewards_with(
            (path, Ops::Pending(signal.clone())),
            18,
            owner.clone(),
            true,
            cancelled,
        );
        tokio::time::timeout(Duration::from_secs(10), signal.notified())
            .await
            .unwrap();
        stop.send(()).unwrap();
        assert!(matches!(
            next(&rx).await,
            Event::MasternodeRewards {
                ask: 18,
                result: Err(CoreError::NotSynced),
                ..
            }
        ));
        core.unlocked = None;
        let (_stop, cancelled) = channel();
        core.read_masternode_rewards(19, owner, true, cancelled);
        assert!(matches!(
            next(&rx).await,
            Event::MasternodeRewards {
                ask: 19,
                result: Err(CoreError::WrongPassword),
                ..
            }
        ));
    }

    #[tokio::test]
    async fn reward_document_id_requires_a_chain_result_even_for_unclear() {
        let (_dir, mut core, rx) = opened();
        let owner = "02".repeat(32);
        core.spend_ask = Some(27);
        let status = journal::WithdrawalStatus::Queued;
        for (ops, expected, id) in [
            (Ops::LoadError, Err(CoreError::NotSynced), None),
            (
                Ops::Send(Err(Error::AlreadyPending)),
                Err(CoreError::Unclear),
                None,
            ),
            (
                Ops::Send(Err(Error::NetworkDisabled)),
                Err(refused(Error::NetworkDisabled)),
                None,
            ),
            (
                Ops::Send(Ok(([8; 32], RewardWithdrawalOutcome::Unclear))),
                Err(CoreError::Unclear),
                Some([8; 32]),
            ),
            (
                Ops::Send(Ok(([9; 32], RewardWithdrawalOutcome::Submitted(status)))),
                Ok(status.shown()),
                Some([9; 32]),
            ),
        ] {
            core.withdraw_rewards_with(
                (core.paths.masternode_rewards.clone(), ops),
                owner.clone(),
                42,
                "destination".into(),
                Some(review()),
            )
            .unwrap();
            let Event::RewardWithdrawalResult {
                ask,
                result,
                document_id,
            } = next(&rx).await
            else {
                panic!("withdrawal")
            };
            assert_eq!((ask, result, document_id), (Some(27), expected, id));
        }
        core.unlocked.as_mut().unwrap().keys = None;
        for (pro_tx, amount, expected) in [
            ("bad".into(), 0, CoreError::BadAmount),
            (owner.clone(), Duffs::MAX, CoreError::BadAmount),
            ("bad".into(), 1, refused(Error::UnverifiedPayout)),
            (owner.clone(), 1, CoreError::WrongPassword),
        ] {
            assert_eq!(
                core.withdraw_rewards(pro_tx, amount, String::new(), None),
                Err(expected)
            );
        }
        core.unlocked = None;
        assert_eq!(
            core.withdraw_rewards(owner, 1, String::new(), None),
            Err(CoreError::WrongPassword)
        );
        tokio::task::yield_now().await;
        assert!(rx.try_recv().is_err());
    }
}

//! Funding the wallet's own Platform address from Core: the core checks
//! all the form sees before anything is locked — the network, the threshold, the
//! address being the wallet's own, Core covering the lock and its fee, the sync — then locks and
//! credits in the background. A funding cut short after the lock is finished with
//! `ResumeFundAddress`, from the same lock, without new money.

use crate::real::*;
use evolite_api::address_fund::{FundRefusal, fund_plan};
use evolite_chain::chain::address_fund::FundLock;

/// The words for a funding the plan refuses.
fn refusal(why: FundRefusal) -> CoreError {
    match why {
        FundRefusal::BelowLeast { .. } => CoreError::BadAmount,
        FundRefusal::NotEnough { .. } => CoreError::NotEnough,
    }
}

/// Whether the funding waiting for «Continue» holds a new one back: it does until its
/// «Continue» fails in this run — then a new lock may be made, and the old one is
/// still offered.
fn holds_back(
    waiting: Option<&FundLock>,
    resume_failed: &std::collections::HashSet<String>,
) -> bool {
    waiting.is_some_and(|l| !resume_failed.contains(&l.txid))
}

/// Not on mainnet until it is measured there — the network
/// matrix's `PlatformAddressTopUp`.
fn on_this_network(network: evolite_api::Network) -> Result<(), CoreError> {
    use evolite_api::features::{Feature, on};
    if !on(Feature::PlatformAddressTopUp, network) {
        return Err(CoreError::NotAvailable(
            tr!("Topping up the Platform address from Core is not available on mainnet yet").into(),
        ));
    }
    Ok(())
}

impl Real {
    /// The wallet, its keys, and the address to credit — the one the wallet shows, its own
    /// (AC-T3: the funding goes nowhere else) — once the network, the lock and the sync allow.
    async fn fund_ready(
        &self,
    ) -> Result<
        (
            Arc<platform_wallet::PlatformWallet>,
            key_wallet::Wallet,
            PlatformAddress,
        ),
        CoreError,
    > {
        on_this_network(crate::network::current())?;
        let open = self
            .unlocked
            .as_ref()
            .ok_or(CoreError::NotAvailable(tr!("The wallet is locked").into()))?;
        let status = self.chain.status();
        if !coins_known(&status, true)
            || status.phase == Phase::Error
            || !self.chain.platform_ready()
        {
            return Err(CoreError::NotSynced);
        }
        let keys = open
            .keys
            .clone()
            .ok_or(CoreError::NotAvailable(tr!("The keys are not open").into()))?;
        let wallet = loaded(&self.chain, &open.id).await?;
        let (address, _) = self
            .chain
            .platform_address(&wallet)
            .await
            .map_err(CoreError::Failed)?;
        let to =
            PlatformAddress::from_bech32m_string(&address).map_err(|_| CoreError::BadAddress)?;
        Ok((wallet, keys, to))
    }

    /// Checks everything the form sees and funds the wallet's Platform address in the
    /// background so that it gets at least `amount` duffs. The answer is
    /// `Done { what: DoneWhat::FundAddress }`.
    pub(in crate::real) async fn fund_address(&mut self, amount: Duffs) -> Result<(), CoreError> {
        let amount = positive_duffs(amount)? as Duffs;
        let (wallet, keys, to) = self.fund_ready().await?;
        // A cut-short funding is finished first, with the money already locked for it — unless
        // its «Continue» failed in this run (never held back for good).
        let waiting = self.waiting_fund(&wallet).await;
        let failed = self
            .fund_resume_failed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if holds_back(waiting.as_ref(), &failed) {
            return Err(CoreError::NotAvailable(
                tr!("First finish the stopped top-up of the Platform address — its money is already locked").into(),
            ));
        }
        let fees = self.fees_now(0).await;
        let spendable = {
            let state = wallet.state().await;
            convert::core_balance(&state.core_wallet) - convert::unsignable(&state.core_wallet)
        };
        #[cfg(test)]
        let spendable = if self.chain.fund_calls_for_test().is_some() {
            1_000_000
        } else {
            spendable
        };
        let plan = fund_plan(amount, false, spendable, &fees).map_err(refusal)?;
        self.fund_in_background(wallet, keys, to, plan.lock as u64, None)
    }

    /// Finishes the cut-short funding in the background with the lock already made: no new
    /// money. Refused when nothing waits (an earlier one went through: no second transition).
    pub(in crate::real) async fn resume_fund_address(&mut self) -> Result<(), CoreError> {
        let (wallet, keys, shown) = self.fund_ready().await?;
        let Some(waiting) = self.waiting_fund(&wallet).await else {
            return Err(CoreError::NotAvailable(
                tr!("Nothing to continue: the top-up of the Platform address is already credited")
                    .into(),
            ));
        };
        // To the address it was signed for, as recorded; with no record (a restore),
        // to the one shown now — the dialog says which (`resume_address`).
        let to = PlatformAddress::from_bech32m_string(&self.resume_address(&waiting, &shown))
            .unwrap_or(shown);
        self.fund_in_background(wallet, keys, to, 0, Some(waiting))
    }

    /// Where «Continue» of `lock` credits: the address recorded when it
    /// was built, or `shown` (the one the wallet shows now) when there is no record.
    pub(in crate::real) fn resume_address(
        &self,
        lock: &FundLock,
        shown: &PlatformAddress,
    ) -> String {
        resume_address(
            self.fund_intents.address(&lock.txid),
            &shown.to_bech32m_string(crate::network::dash()),
        )
    }

    /// The funding of the address that waits for «Continue» (the chain's `waiting_lock`):
    /// made here and cut short, or found on chain after a restore; never one Platform
    /// proved it took.
    pub(in crate::real) async fn waiting_fund(
        &self,
        wallet: &platform_wallet::PlatformWallet,
    ) -> Option<FundLock> {
        let open = self.chain.open_fund_locks(wallet).await;
        // A set-aside lock-status.json says nothing of what Platform took before.
        let known = !self.lock_status.was_set_aside();
        evolite_chain::chain::address_fund::waiting_lock_knowing(
            &open,
            |txid| self.lock_status.answer(txid),
            known,
        )
        .cloned()
    }

    /// One funding at a time, as one asset lock at a time (an identity's too: they draw on the
    /// same coins).
    fn fund_in_background(
        &self,
        wallet: Arc<platform_wallet::PlatformWallet>,
        keys: key_wallet::Wallet,
        to: PlatformAddress,
        lock: u64,
        resumed: Option<FundLock>,
    ) -> Result<(), CoreError> {
        let Some(busy) = self.identity_busy.take() else {
            return Err(CoreError::NotAvailable(
                tr!("An identity is already being made or topped up").into(),
            ));
        };
        let chain = self.chain.clone();
        let refresh = self.refresher();
        let failed = self.fund_resume_failed.clone();
        let lock_status = self.lock_status.clone();
        let intents = self.fund_intents.clone();
        let out = self.out.clone();
        self.answer_later("task:fund_address", async move {
            let done = |result| Event::Done {
                what: DoneWhat::FundAddress,
                result,
                ask: None,
            };
            let (out_point, instant, locked) = match &resumed {
                Some(l) => (l.out_point, l.instant, l.amount),
                // A new funding: the lock first, then where it goes is recorded, then
                // Platform is asked — a funding cut short after the lock credits the address it
                // was signed for.
                None => match chain.lock_for_address(&wallet, &keys, lock).await {
                    Ok((out_point, instant)) => {
                        intents.put(
                            &out_point.txid.to_string(),
                            &to.to_bech32m_string(crate::network::dash()),
                            evolite_chain::fund_intents::unix_now(),
                        );
                        (out_point, instant, lock)
                    }
                    Err(e) => {
                        drop(busy);
                        refresh();
                        return done(Err(identity_failure(e)));
                    }
                },
            };
            // QA's `--stop-after asset-lock` (dev-tools): the lock built, recorded and
            // stored, then the process ends before Platform is asked.
            #[cfg(feature = "dev-stops")]
            if resumed.is_none() && crate::dev_stop::wanted_after_asset_lock() {
                crate::diag::record_now(crate::diag::Record::Answer {
                    what: "stop_after_asset_lock",
                    outcome: "exit",
                });
                std::process::exit(0);
            }
            let result = chain
                .fund_address(&wallet, &keys, to, out_point)
                .await
                .map_err(identity_failure);
            let credited =
                result.as_ref().ok().copied().flatten().map(|credits| {
                    (credits / evolite_api::address_plan::CREDITS_PER_DUFF) as Duffs
                });
            // QA's AC-T5: by which proof, and what came of what was locked — what
            // Platform kept is the difference. Kinds and amounts, no txid or address.
            crate::diag::record(crate::diag::Record::AddressFund {
                proof: if instant { "instant" } else { "chain" },
                locked: locked as Duffs,
                credited,
            });
            if result.is_ok() {
                // Taken: the snapshot marks its record so once the lock is no longer open (it still
                // names the line). What came, ahead of the «Done» it belongs to.
                if let Some(credited) = credited {
                    let _ = out.send(Event::AddressFunded { credited });
                }
            }
            let result = result.map(|_| ());
            // A «Continue» that failed holds no new funding back, and Platform is
            // asked again whether it took the lock (then «Continue» goes).
            if let (Some(resumed), Err(_)) = (&resumed, &result) {
                failed
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(resumed.txid.clone());
                lock_status.ask_again(&resumed.txid);
            }
            drop(busy);
            refresh();
            done(result)
        });
        Ok(())
    }
}

/// Where «Continue» credits: the recorded address, else the one shown now.
pub(in crate::real) fn resume_address(recorded: Option<String>, shown: &str) -> String {
    recorded.unwrap_or_else(|| shown.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stopped funding holds a new one back until its «Continue» fails in this run.
    #[test]
    fn a_failed_continue_does_not_hold_a_new_funding_back() {
        let lock = FundLock {
            txid: "ab".repeat(32),
            out_point: key_wallet::dashcore::OutPoint::new(
                key_wallet::dashcore::Txid::from_byte_array([0xab; 32]),
                0,
            ),
            amount: 10_012_000,
            made_here: true,
            instant: true,
        };
        let mut failed = std::collections::HashSet::new();
        assert!(!holds_back(None, &failed), "nothing stopped");
        assert!(
            holds_back(Some(&lock), &failed),
            "finish the stopped one first"
        );
        failed.insert(lock.txid.clone());
        assert!(!holds_back(Some(&lock), &failed), "its «Continue» failed");
    }

    /// Mainnet answers «not available yet»; testnet goes on.
    #[test]
    fn not_on_mainnet_yet() {
        assert!(matches!(
            on_this_network(evolite_api::Network::Mainnet),
            Err(CoreError::NotAvailable(_))
        ));
        assert_eq!(on_this_network(evolite_api::Network::Testnet), Ok(()));
    }

    /// The plan's refusals in the interface's words: under the threshold is a wrong amount,
    /// more than Core holds is «not enough».
    #[test]
    fn a_refused_plan_reads_as_the_form_expects() {
        assert_eq!(
            refusal(FundRefusal::BelowLeast { least: 35_000 }),
            CoreError::BadAmount
        );
        assert_eq!(
            refusal(FundRefusal::NotEnough { most: 1 }),
            CoreError::NotEnough
        );
    }
}

#[cfg(test)]
mod resume_tests {
    use super::*;

    /// «Continue» credits the address recorded when the lock was built
    /// (QA's C2 was signed to `kr95`); with no record — after a restore — the one shown now.
    #[test]
    fn continue_credits_the_recorded_address_else_the_shown_one() {
        assert_eq!(
            resume_address(Some("tdash1kr95".into()), "tdash1kpmx"),
            "tdash1kr95"
        );
        assert_eq!(resume_address(None, "tdash1kpmx"), "tdash1kpmx");
    }
}

#[cfg(test)]
mod offline {
    use super::*;
    use crate::real::ops::contracts::offline::{close_wallet, next, wallet};

    async fn done(rx: &Receiver<Event>) -> Result<(), CoreError> {
        let Event::Done {
            what: DoneWhat::FundAddress,
            result,
            ..
        } = next(rx).await
        else {
            panic!("funding result")
        };
        result
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn address_path_funding_reuses_the_lock_and_credits_the_proved_gain_once() {
        let (mut core, rx) = wallet("fund-resume").await;
        let fees = core.fees_now(0).await;
        let least = fees.address_fund_least();
        assert!(least > 1);
        assert_eq!(
            core.fund_address(least - 1).await,
            Err(CoreError::BadAmount)
        );
        assert_eq!(core.fund_address(least).await, Err(CoreError::NotEnough));
        let plan = fund_plan(least, false, 1_000_000, &fees).unwrap();
        assert_eq!(plan.lock, fees.address_fund_lock_min);
        assert_eq!(plan.total, plan.lock + fees.core_payment_for(plan.lock));
        assert!(matches!(
            fund_plan(least, false, plan.total - 1, &fees),
            Err(FundRefusal::NotEnough { .. })
        ));
        assert_eq!(fund_plan(least, false, plan.total, &fees), Ok(plan));
        let before = 9_000_000;
        let gain = (least as u64 + 1) * 1_000 + 999;
        core.chain.fund_replies_for_test(
            Some(before),
            vec![
                Err("proof unavailable".into()),
                Err("retry later".into()),
                Ok(before + gain),
            ],
        );
        core.fund_address(least).await.unwrap();
        assert_eq!(
            done(&rx).await,
            Err(CoreError::Failed("proof unavailable".into()))
        );
        let (locked, calls) = core.chain.fund_calls_for_test().unwrap();
        assert_eq!(locked, Some(plan.lock as u64));
        assert_eq!(calls.len(), 1);
        let (point, to) = calls[0];
        let txid = point.txid.to_string();
        assert_eq!(
            core.fund_intents.address(&txid),
            Some(to.to_bech32m_string(crate::network::dash()))
        );
        assert!(matches!(
            core.fund_address(least).await,
            Err(CoreError::NotAvailable(_))
        ));
        core.resume_fund_address().await.unwrap();
        assert_eq!(
            done(&rx).await,
            Err(CoreError::Failed("retry later".into()))
        );
        assert!(core.fund_resume_failed.lock().unwrap().contains(&txid));
        core.resume_fund_address().await.unwrap();
        assert!(matches!(next(&rx).await,Event::AddressFunded{credited} if credited==least+1));
        assert_eq!(done(&rx).await, Ok(()));
        assert!(matches!(
            core.resume_fund_address().await,
            Err(CoreError::NotAvailable(_))
        ));
        assert_eq!(
            core.chain.fund_calls_for_test().unwrap().1,
            vec![(point, to); 3]
        );
        assert!(rx.try_recv().is_err());
        close_wallet(core).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn address_path_unproved_starting_balance_does_not_invent_a_credit() {
        let (mut core, rx) = wallet("fund-unknown").await;
        core.chain
            .fund_replies_for_test(None, vec![Ok(120_000_000)]);
        core.fund_address(100_000).await.unwrap();
        assert_eq!(done(&rx).await, Ok(()));
        assert!(matches!(
            core.resume_fund_address().await,
            Err(CoreError::NotAvailable(_))
        ));
        assert_eq!(core.chain.fund_calls_for_test().unwrap().1.len(), 1);
        assert!(rx.try_recv().is_err());
        close_wallet(core).await;
    }
}

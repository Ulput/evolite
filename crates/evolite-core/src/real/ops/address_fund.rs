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
pub(in crate::real) fn holds_back(
    waiting: Option<&FundLock>,
    resume_failed: &std::collections::HashSet<key_wallet::dashcore::OutPoint>,
) -> bool {
    waiting.is_some_and(|l| !resume_failed.contains(&l.out_point))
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
    /// money. A missing or changed candidate does not prove that Platform credited it.
    pub(in crate::real) async fn resume_fund_address(
        &mut self,
        lock: &str,
        address: &str,
        locked: Duffs,
    ) -> Result<(), CoreError> {
        let (wallet, keys, shown) = self.fund_ready().await?;
        let Some(waiting) = self
            .waiting_fund_for(&wallet, Some(lock))
            .await
            .filter(|l| i64::try_from(l.amount) == Ok(locked))
        else {
            return Err(CoreError::NotAvailable(
                tr!("Check the payment again").into(),
            ));
        };
        // To the address it was signed for, as recorded; with no record (a restore),
        // to the one shown now — the dialog says which (`resume_address`).
        if address != self.resume_address(&waiting, &shown) {
            // A stale or altered command is not an attempt on the current row.
            return Err(CoreError::BadAddress);
        }
        let Ok(to) = PlatformAddress::from_bech32m_string(address) else {
            return Err(self.invalid_funding_destination(&waiting));
        };
        if !platform_address_here(address) || !self.chain.owns_funding_address(&wallet, to).await {
            return Err(self.invalid_funding_destination(&waiting));
        }
        self.fund_in_background(wallet, keys, to, 0, Some(waiting))
    }

    /// Only after all reviewed fields matched. Nothing was submitted, so keep any
    /// proved NotSeen answer that makes a recovered lock visible in the next snapshot.
    fn invalid_funding_destination(&self, waiting: &FundLock) -> CoreError {
        self.fund_resume_failed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(waiting.out_point);
        CoreError::BadAddress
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
        self.waiting_fund_for(wallet, None).await
    }

    /// Restrict the candidates before checking Platform's answers. A new first entry
    /// must neither replace the reviewed output nor hide a still eligible one.
    async fn waiting_fund_for(
        &self,
        wallet: &platform_wallet::PlatformWallet,
        selected: Option<&str>,
    ) -> Option<FundLock> {
        let mut open = self.chain.open_fund_locks(wallet).await;
        if let Some(selected) = selected {
            open.retain(|l| l.out_point.to_string() == selected);
        }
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
                    .insert(resumed.out_point);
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
        failed.insert(key_wallet::dashcore::OutPoint::new(lock.out_point.txid, 1));
        assert!(
            holds_back(Some(&lock), &failed),
            "a different credit output failed"
        );
        failed.insert(lock.out_point);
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

    fn recheck() -> CoreError {
        CoreError::NotAvailable("Check the payment again".into())
    }

    fn pending(index: u32) -> FundLock {
        let txid = key_wallet::dashcore::Txid::from_byte_array([31; 32]);
        FundLock {
            txid: txid.to_string(),
            out_point: key_wallet::dashcore::OutPoint::new(txid, index),
            amount: 121_000,
            made_here: true,
            instant: true,
        }
    }

    async fn shown(core: &mut Real) -> (UnfinishedAddressTopUp, Duffs) {
        // A snapshot reads the store-only wallet's height. Restore the offline peer's
        // synced height for the next command in this test.
        let tip = core.chain.status().headers.unwrap().height;
        let wallet = core.snapshot().await.wallet.unwrap();
        core.chain.note_wallet_synced(Some(tip));
        (
            wallet.unfinished_address_top_up.unwrap(),
            wallet.balances.platform_address,
        )
    }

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
        let lock = point.to_string();
        let address = to.to_bech32m_string(crate::network::dash());
        core.resume_fund_address(&lock, &address, plan.lock)
            .await
            .unwrap();
        assert_eq!(
            done(&rx).await,
            Err(CoreError::Failed("retry later".into()))
        );
        assert!(core.fund_resume_failed.lock().unwrap().contains(&point));
        core.resume_fund_address(&lock, &address, plan.lock)
            .await
            .unwrap();
        assert!(matches!(next(&rx).await,Event::AddressFunded{credited} if credited==least+1));
        assert_eq!(done(&rx).await, Ok(()));
        assert_eq!(
            core.resume_fund_address(&lock, &address, plan.lock).await,
            Err(recheck())
        );
        assert_eq!(
            core.chain.fund_calls_for_test().unwrap().1,
            vec![(point, to); 3]
        );
        assert!(rx.try_recv().is_err());
        close_wallet(core).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn pinned_recovery_rejects_a_changed_output_amount_or_address_before_funding() {
        let (mut core, rx) = wallet("fund-pinned").await;
        core.chain
            .fund_replies_for_test(Some(0), vec![Err("stopped".into()), Ok(90_000_000)]);
        core.fund_address(100_000).await.unwrap();
        assert_eq!(done(&rx).await, Err(CoreError::Failed("stopped".into())));
        let (amount, calls) = core.chain.fund_calls_for_test().unwrap();
        let amount = amount.unwrap() as Duffs;
        let (point, to) = calls[0];
        let txid = point.txid.to_string();
        let lock = point.to_string();
        let address = to.to_bech32m_string(crate::network::dash());
        let original = shown(&mut core).await;
        assert!(original.0.holds_back);
        for (wrong, value) in [
            (format!("{txid}:1"), amount),
            (format!("{}:0", "12".repeat(32)), amount),
            (lock.clone(), amount + 1),
        ] {
            assert_eq!(
                core.resume_fund_address(&wrong, &address, value).await,
                Err(recheck())
            );
            assert_eq!(shown(&mut core).await, original);
            assert_eq!(core.chain.fund_calls_for_test().unwrap().1, calls);
            assert!(rx.try_recv().is_err());
        }
        let foreign = PlatformAddress::P2pkh([42; 20]).to_bech32m_string(crate::network::dash());
        assert_eq!(
            core.resume_fund_address(&lock, &foreign, amount).await,
            Err(CoreError::BadAddress)
        );
        assert_eq!(shown(&mut core).await, original);
        for recorded in [
            foreign,
            "invalid".to_owned(),
            to.to_bech32m_string(key_wallet::Network::Mainnet),
        ] {
            core.fund_intents
                .put(&txid, &recorded, evolite_chain::fund_intents::unix_now());
            assert_eq!(
                core.resume_fund_address(&lock, &recorded, amount).await,
                Err(CoreError::BadAddress)
            );
            assert_eq!(
                core.resume_fund_address(&lock, &address, amount).await,
                Err(CoreError::BadAddress)
            );
        }
        assert_eq!(core.chain.fund_calls_for_test().unwrap().1, calls);
        assert!(rx.try_recv().is_err());
        core.fund_intents
            .put(&txid, &address, evolite_chain::fund_intents::unix_now());
        core.resume_fund_address(&lock, &address, amount)
            .await
            .unwrap();
        assert!(matches!(
            next(&rx).await,
            Event::AddressFunded { credited: 90_000 }
        ));
        assert_eq!(done(&rx).await, Ok(()));
        assert_eq!(
            core.chain.fund_calls_for_test().unwrap().1,
            vec![(point, to); 2]
        );
        close_wallet(core).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn pinned_recovery_bad_saved_destination_keeps_the_lock_and_allows_new_funding() {
        let foreign = PlatformAddress::P2pkh([42; 20]);
        for (name, recorded) in [
            ("fund-invalid", "invalid".to_owned()),
            (
                "fund-foreign",
                foreign.to_bech32m_string(crate::network::dash()),
            ),
            (
                "fund-other-network",
                foreign.to_bech32m_string(key_wallet::Network::Mainnet),
            ),
        ] {
            let (mut core, rx) = wallet(name).await;
            let old = pending(0);
            core.chain
                .fund_replies_for_test(Some(0), vec![Ok(100_000_000)]);
            core.chain.fund_pending_for_test(vec![old.clone()]);
            core.fund_intents.put(
                &old.txid,
                &recorded,
                evolite_chain::fund_intents::unix_now(),
            );
            let (mut row, balance) = shown(&mut core).await;
            assert_eq!(row.lock, old.out_point.to_string());
            assert_eq!(row.address, recorded);
            assert!(row.holds_back);
            assert_eq!(
                core.resume_fund_address(&row.lock, "changed", row.locked)
                    .await,
                Err(CoreError::BadAddress)
            );
            assert_eq!(shown(&mut core).await, (row.clone(), balance));
            assert!(matches!(
                core.fund_address(100_000).await,
                Err(CoreError::NotAvailable(_))
            ));
            assert_eq!(
                core.resume_fund_address(&row.lock, &row.address, row.locked)
                    .await,
                Err(CoreError::BadAddress)
            );
            row.holds_back = false;
            assert_eq!(shown(&mut core).await, (row.clone(), balance));
            assert_eq!(core.chain.fund_calls_for_test().unwrap(), (None, vec![]));
            assert!(
                rx.try_recv().is_err(),
                "no AddressFunded or background answer"
            );
            // Do not repair the bad record. An independent funding can now complete.
            core.fund_address(100_000).await.unwrap();
            assert!(matches!(
                next(&rx).await,
                Event::AddressFunded { credited: 100_000 }
            ));
            assert_eq!(done(&rx).await, Ok(()));
            let (locked, calls) = core.chain.fund_calls_for_test().unwrap();
            assert!(locked.is_some());
            assert_eq!(calls.len(), 1);
            assert_ne!(calls[0].0, old.out_point);
            assert_eq!(shown(&mut core).await.0, row);
            assert!(rx.try_recv().is_err());
            close_wallet(core).await;
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn pinned_recovery_keeps_the_selected_address_output_when_equal_locks_reorder() {
        let (mut core, rx) = wallet("fund-reordered").await;
        let (selected, other) = (pending(0), pending(1));
        core.chain
            .fund_replies_for_test(Some(0), vec![Ok(100_000_000)]);
        core.chain
            .fund_pending_for_test(vec![selected.clone(), other.clone()]);
        let (review, _) = shown(&mut core).await;
        assert_eq!(review.lock, selected.out_point.to_string());
        core.chain
            .fund_pending_for_test(vec![other.clone(), selected.clone()]);
        let (now, _) = shown(&mut core).await;
        assert_eq!(now.lock, other.out_point.to_string());
        assert_eq!(now.locked, review.locked);
        assert_eq!(now.address, review.address);
        core.resume_fund_address(&review.lock, &review.address, review.locked)
            .await
            .unwrap();
        assert!(matches!(
            next(&rx).await,
            Event::AddressFunded { credited: 100_000 }
        ));
        assert_eq!(done(&rx).await, Ok(()));
        assert_eq!(
            core.resume_fund_address(&review.lock, &review.address, review.locked)
                .await,
            Err(recheck())
        );
        let to = PlatformAddress::from_bech32m_string(&review.address).unwrap();
        assert_eq!(
            core.chain.fund_calls_for_test().unwrap(),
            (None, vec![(selected.out_point, to)])
        );
        assert_eq!(shown(&mut core).await.0, now);
        assert!(rx.try_recv().is_err());
        close_wallet(core).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn pinned_recovery_unknown_platform_status_is_not_a_credit() {
        let (mut core, rx) = wallet("fund-unproved-lock").await;
        let old = pending(0);
        core.chain.fund_replies_for_test(Some(0), vec![]);
        core.chain.fund_pending_for_test(vec![old.clone()]);
        let (row, balance) = shown(&mut core).await;
        // A recovered lock with no answer yet is neither selectable nor proved credited.
        core.chain.fund_pending_for_test(vec![FundLock {
            made_here: false,
            ..old.clone()
        }]);
        assert_eq!(
            core.resume_fund_address(&row.lock, &row.address, row.locked)
                .await,
            Err(recheck())
        );
        let snapshot = core.snapshot().await.wallet.unwrap();
        assert!(snapshot.unfinished_address_top_up.is_none());
        assert_eq!(snapshot.balances.platform_address, balance);
        let wallet = core
            .chain
            .wallet(&core.unlocked.as_ref().unwrap().id)
            .await
            .unwrap();
        let pending = core.chain.open_fund_locks(&wallet).await;
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].out_point, old.out_point);
        drop(wallet);
        assert_eq!(core.chain.fund_calls_for_test().unwrap(), (None, vec![]));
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
        let (locked, calls) = core.chain.fund_calls_for_test().unwrap();
        let (point, to) = calls[0];
        assert_eq!(
            core.resume_fund_address(
                &point.to_string(),
                &to.to_bech32m_string(crate::network::dash()),
                locked.unwrap() as Duffs
            )
            .await,
            Err(recheck())
        );
        assert_eq!(core.chain.fund_calls_for_test().unwrap().1.len(), 1);
        assert!(rx.try_recv().is_err());
        close_wallet(core).await;
    }
}

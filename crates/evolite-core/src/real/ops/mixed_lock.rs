//! Fully mixed coins to Platform — a new identity (path M), the shown
//! identity's top-up (UC-7), the pool (UC-8) — through an asset lock of the chosen denominations
//! (`Chain::mixed_lock`). The coins: only fully mixed final denominations, no change, no other
//! coin (R-M3); the exact set for the amount first, else the least excess (R-M1); that excess
//! goes into the credits or the pool, with the person's yes above 0.01 DASH (И7).

use crate::real::*;
use evolite_chain::chain::mixed_lock::MixedLockFor;
use evolite_chain::coinjoin::{DENOMINATIONS, largest_exact_at_most, pick_denominations};

/// И7: an excess above this needs the person's yes (0.01 DASH, as a payment from «Mixed»).
const EXCESS_ASKED: Duffs = MIXED_EXCESS_MAX;

/// The quote of `pick` for `amount`, from coins worth `values`, with `coins` chosen.
fn lock_quote(
    amount: Duffs,
    pick: &evolite_chain::coinjoin::Pick,
    values: &[u64],
) -> MixedLockQuote {
    let nominal = pick.nominal as Duffs;
    let excess = nominal.saturating_sub(amount);
    MixedLockQuote {
        amount,
        nominal,
        exact: pick.exact,
        excess,
        confirm: excess > EXCESS_ASKED,
        coins: pick.coins(),
        fee: evolite_chain::mixed_pay::usual_fee(pick.coins() as usize) as Duffs,
        exactly: (!pick.exact)
            .then(|| largest_exact_at_most(amount as u64, values).map(|v| v as Duffs))
            .flatten(),
    }
}

/// И7: an excess over the bound only when `accepted` is that very excess; the refusal names
/// it and, when there is one, the exact amount below.
fn excess_agreed(quote: &MixedLockQuote, accepted: Duffs) -> Result<(), CoreError> {
    if quote.confirm && accepted != quote.excess {
        return Err(CoreError::MixedExcess {
            excess: quote.excess,
            suggested: quote.exactly,
        });
    }
    Ok(())
}

impl Real {
    /// The fully mixed coins that pay `amount`, and their quote: read from the wallet,
    /// nothing reserved. `NotEnough` when the fully mixed ones do not reach it.
    async fn mixed_lock_choice(
        &self,
        wallet: &platform_wallet::PlatformWallet,
        amount: Duffs,
    ) -> Result<(Vec<key_wallet::Utxo>, MixedLockQuote), CoreError> {
        let positive = positive_duffs(amount)?;
        let spendable: Vec<key_wallet::Utxo> = {
            let state = wallet.state().await;
            convert::mixed_coins(&state.core_wallet, &self.stored_history, |txid| {
                self.chain.instant_lock_verified(txid)
            })
            .into_iter()
            .filter(|c| c.spendable)
            .map(|c| c.utxo)
            .collect()
        };
        let values: Vec<u64> = spendable.iter().map(|u| u.txout.value).collect();
        let pick = pick_denominations(positive, &values).ok_or(CoreError::NotEnough)?;
        let mut need = pick.counts;
        let chosen = spendable
            .into_iter()
            .filter(
                |u| match DENOMINATIONS.iter().position(|d| *d == u.txout.value) {
                    Some(k) if need[k] > 0 => {
                        need[k] -= 1;
                        true
                    }
                    _ => false,
                },
            )
            .collect();
        Ok((chosen, lock_quote(amount, &pick, &values)))
    }

    /// What `PreviewMixedLock` answers.
    pub(in crate::real) async fn preview_mixed_lock(
        &self,
        amount: Duffs,
    ) -> Result<MixedLockQuote, CoreError> {
        let id = self
            .unlocked
            .as_ref()
            .ok_or(CoreError::NotAvailable(tr!("The wallet is locked").into()))?
            .id;
        let status = self.chain.status();
        if !coins_known(&status, true) || status.phase == Phase::Error {
            return Err(CoreError::NotSynced);
        }
        let wallet = loaded(&self.chain, &id).await?;
        Ok(self.mixed_lock_choice(&wallet, amount).await?.1)
    }

    /// What every mixed-coin lock needs before anything moves: the wallet open with its keys,
    /// Core and Platform in step, the coins chosen and their excess agreed.
    async fn mixed_lock_start(
        &self,
        amount: Duffs,
        accept_excess: Duffs,
    ) -> Result<
        (
            WalletId,
            Arc<platform_wallet::PlatformWallet>,
            key_wallet::Wallet,
            Vec<key_wallet::Utxo>,
        ),
        CoreError,
    > {
        let open = self
            .unlocked
            .as_ref()
            .ok_or(CoreError::NotAvailable(tr!("The wallet is locked").into()))?;
        let id = open.id;
        let keys = open
            .keys
            .clone()
            .ok_or(CoreError::NotAvailable(tr!("The keys are not open").into()))?;
        let status = self.chain.status();
        if !coins_known(&status, true)
            || status.phase == Phase::Error
            || !self.chain.platform_ready()
        {
            return Err(CoreError::NotSynced);
        }
        let wallet = loaded(&self.chain, &id).await?;
        let (coins, quote) = self.mixed_lock_choice(&wallet, amount).await?;
        excess_agreed(&quote, accept_excess)?;
        Ok((id, wallet, keys, coins))
    }

    /// Path M: a new identity from fully mixed coins, then `name` as from
    /// Core. Refused before anything moves as a creation from Core is, and when the coins do not
    /// reach `amount` or its excess is not agreed.
    pub(in crate::real) async fn create_identity_from_mixed(
        &mut self,
        name: Option<&str>,
        amount: Duffs,
        accept_excess: Duffs,
    ) -> Result<(), CoreError> {
        let label = identity::new_identity_label(name)?;
        let (id, wallet, keys, coins) = self.mixed_lock_start(amount, accept_excess).await?;
        if self.unfinished_identity(&wallet).await.is_some() {
            return Err(CoreError::NotAvailable(
                tr!("First finish the stopped identity — its money is already locked").into(),
            ));
        }
        if self.pool_identity_waiting() {
            return Err(CoreError::NotAvailable(
                tr!("The identity from the pool is still being checked — wait for its outcome")
                    .into(),
            ));
        }
        let Some(busy) = self.identity_busy.take() else {
            return Err(CoreError::NotAvailable(
                tr!("An identity is already being made").into(),
            ));
        };
        let needed = self.fees_now(0).await.name_credits_needed();
        let chain = self.chain.clone();
        let dirty = self.dirty.clone();
        let pending = self.pending_names();
        let (out, wake) = (self.out.clone(), self.wake.clone());
        let unclear = self.unclear.clone();
        self.answer_later("task:create_identity_from_mixed", async move {
            let available = match label.clone() {
                Some(label) => {
                    super::names::within(&chain, |c| async move { c.name_available(&label).await })
                        .await
                }
                None => Ok(true),
            };
            let result = match available {
                Ok(false) => Err(CoreError::NotAvailable(format!(
                    tr!("The name @{label} is already taken, the money is untouched"),
                    // default-ok: error text only: no label is empty
                    label = label.as_deref().unwrap_or_default()
                ))),
                Err(e) => Err(read_failure(e)),
                Ok(true) => async {
                    let index = chain.next_identity_index(&wallet, &keys).await?;
                    super::identity::watch_creation(
                        chain.clone(),
                        wallet.clone(),
                        index,
                        busy.flag(),
                        out,
                        wake,
                    );
                    identity::remember_name(&pending, index, label.as_deref())?;
                    let lock = chain
                        .mixed_lock(
                            &wallet,
                            &keys,
                            &coins,
                            MixedLockFor::Identity { slot: index },
                        )
                        .await?;
                    if let Err(e) = chain
                        .create_identity_from_lock(
                            &wallet,
                            &keys,
                            index,
                            label.as_deref(),
                            lock.out_point,
                            needed,
                        )
                        .await
                    {
                        super::identity::name_not_seen(
                            &chain,
                            &wallet,
                            index,
                            label.as_deref(),
                            &e,
                            &unclear,
                        )
                        .await;
                        return Err(e);
                    }
                    pending.remove(index)?;
                    Ok(index)
                }
                .await
                .map_err(core_failure),
            };
            let result = identity::choose_created(id, result);
            drop(busy);
            dirty.store(true, Ordering::Relaxed);
            Event::Done {
                what: DoneWhat::Identity,
                result,
                ask: None,
            }
        });
        Ok(())
    }

    /// UC-7: the shown identity topped up from fully mixed coins, through its
    /// slot's bound top-up account. Refused as a top-up from Core is.
    pub(in crate::real) async fn top_up_from_mixed(
        &mut self,
        amount: Duffs,
        accept_excess: Duffs,
    ) -> Result<(), CoreError> {
        let (id, wallet, keys, coins) = self.mixed_lock_start(amount, accept_excess).await?;
        if self.top_up_to_finish(&wallet).await {
            return Err(CoreError::NotAvailable(
                tr!("First finish the stopped top-up — its money is already locked").into(),
            ));
        }
        let Some(busy) = self.identity_busy.take() else {
            return Err(CoreError::NotAvailable(
                tr!("An identity is already being made or topped up").into(),
            ));
        };
        let chain = self.chain.clone();
        let refresh = self.refresher();
        let pinned = self.shown_now(id);
        self.answer_later("task:top_up_from_mixed", async move {
            let result = match pinned_acting(&wallet, pinned).await {
                Some((shown, me)) => {
                    async {
                        let slot = wallet_identity_ids(&wallet)
                            .await
                            .into_iter()
                            .find(|(id, _)| *id == shown)
                            .map(|(_, slot)| slot)
                            .ok_or(tr!("The wallet has no identity"))?;
                        let lock = chain
                            .mixed_lock(&wallet, &keys, &coins, MixedLockFor::TopUp { slot })
                            .await?;
                        chain
                            .top_up_from_lock(&wallet, &keys, &me, lock.out_point)
                            .await
                    }
                    .await
                }
                None => Err(tr!("The wallet has no identity").to_string()),
            };
            let result = result
                .map(|_| ())
                .map_err(super::identity::identity_failure);
            drop(busy);
            refresh();
            Event::Done {
                what: DoneWhat::TopUp,
                result,
                ask: None,
            }
        });
        Ok(())
    }

    /// UC-8: fully mixed coins into the pool. Refused as a pool move is (the
    /// pool connected and free), and while a transfer to the pool cut short waits for its own
    /// lock.
    pub(in crate::real) async fn shield_from_mixed(
        &mut self,
        amount: Duffs,
        accept_excess: Duffs,
    ) -> Result<(), CoreError> {
        let (_, wallet, _, coins) = self.mixed_lock_start(amount, accept_excess).await?;
        if self.chain.unfinished_pool_shield(&wallet).await.is_some() {
            return Err(CoreError::NotAvailable(
                tr!("First finish the stopped transfer to the pool — its money is already locked")
                    .into(),
            ));
        }
        let (_, keys, _) = self.pool_move()?;
        let chain = self.chain.clone();
        self.pool_job(
            "shield-from-mixed",
            async move {
                let lock = chain
                    .mixed_lock(&wallet, &keys, &coins, MixedLockFor::Pool)
                    .await
                    .map_err(core_failure)?;
                chain
                    .shield_from_lock(&wallet, &keys, lock.out_point)
                    .await
                    .map_err(super::pool::pool_error)
            },
            |result| Event::Done {
                what: DoneWhat::Shield,
                result,
                ask: None,
            },
        );
        Ok(())
    }
}

#[cfg(test)]
#[path = "../../../../../tests/reliability/preview_signing/operations.rs"]
mod reliability_preview_signing;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::real::ops::contracts::offline;
    use key_wallet::dashcore::{OutPoint, Transaction, TxIn, TxOut, Txid};
    use key_wallet::managed_account::managed_account_trait::ManagedAccountTrait;
    use key_wallet::managed_account::transaction_record::{
        TransactionDirection, TransactionRecord,
    };
    use key_wallet::transaction_checking::TransactionContext;
    use key_wallet::transaction_checking::transaction_router::TransactionType;
    use platform_wallet::PlatformWallet;

    // The preparation has change (round zero). Each later transaction exchanges one
    // denomination with a stranger. Only the last output is still in the wallet.
    async fn denomination(
        core: &mut Real,
        wallet: &PlatformWallet,
        tag: u8,
        value: u64,
        rounds: u8,
        confirmed: bool,
    ) -> OutPoint {
        let mut state = wallet.state_mut().await;
        let account = state
            .core_wallet
            .accounts
            .coinjoin_accounts
            .get_mut(&0)
            .unwrap();
        let addresses = account.keys().managed_account_type().all_addresses();
        let foreign = |n| OutPoint::new(Txid::from_byte_array([tag; 32]), n);
        let mut point = foreign(0);
        for round in 0..=rounds {
            let at = &addresses[usize::from(round)];
            let mut tx = Transaction {
                version: 2,
                lock_time: 0,
                input: vec![TxIn {
                    previous_output: point,
                    ..Default::default()
                }],
                output: vec![TxOut {
                    value,
                    script_pubkey: at.script_pubkey(),
                }],
                special_transaction_payload: None,
            };
            if round > 0 {
                tx.input.push(TxIn {
                    previous_output: foreign(u32::from(round)),
                    ..Default::default()
                });
            }
            tx.output.push(TxOut {
                value: if round == 0 { 42_000 } else { value },
                script_pubkey: key_wallet::dashcore::ScriptBuf::new_p2pkh(
                    &key_wallet::dashcore::PubkeyHash::from_byte_array([tag; 20]),
                ),
            });
            point = OutPoint::new(tx.txid(), 0);
            if round == rounds {
                let mut coin =
                    key_wallet::Utxo::new(point, tx.output[0].clone(), at.clone(), 900, false);
                coin.is_confirmed = confirmed;
                coin.is_instantlocked = !confirmed;
                account.utxos.insert(point, coin);
            }
            core.stored_history.push(TransactionRecord::new(
                tx,
                key_wallet::account::AccountType::CoinJoin { index: 0 },
                TransactionContext::Mempool,
                TransactionType::Standard,
                TransactionDirection::Internal,
                Vec::new(),
                Vec::new(),
                0,
            ));
        }
        point
    }

    async fn funded(name: &str) -> (Real, Receiver<Event>, Arc<PlatformWallet>, [OutPoint; 2]) {
        let (mut core, rx) = offline::wallet(name).await;
        let wallet = core
            .chain
            .wallet(&core.unlocked.as_ref().unwrap().id)
            .await
            .unwrap();
        let large = denomination(&mut core, &wallet, 1, D01, 4, true).await;
        let small = denomination(&mut core, &wallet, 2, D001, 4, true).await;
        denomination(&mut core, &wallet, 3, D001, 3, true).await;
        denomination(&mut core, &wallet, 4, D001, 4, false).await;
        (core, rx, wallet, [large, small])
    }

    // A second quote alone cannot detect an SDK reservation. Let the funding
    // account filter the inputs for a real unsigned build, then release only our probe.
    async fn assert_free(wallet: &PlatformWallet, expected: [OutPoint; 2]) {
        let mut manager = wallet.wallet_manager().write().await;
        let (held, info) = manager
            .get_wallet_and_info_mut(&wallet.wallet_id())
            .unwrap();
        let funds = info
            .core_wallet
            .accounts
            .coinjoin_accounts
            .get_mut(&0)
            .unwrap();
        let coins = expected.map(|point| funds.utxos[&point].clone());
        let (tx, _, token) =
            evolite_chain::mixed_lock::lock_builder(&coins, coins[0].address.script_pubkey())
                .add_funding_reservation_only(funds, &held.accounts.coinjoin_accounts[&0])
                .build_unsigned_reserved()
                .expect("preview left the inputs available");
        funds.release_reservation_if_owner(&tx, token.unwrap());
        assert_eq!(tx.input.len(), expected.len());
        assert!(
            expected
                .iter()
                .all(|p| tx.input.iter().any(|i| i.previous_output == *p))
        );
        assert!(info.tracked_asset_locks.is_empty());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn preview_selects_only_final_fully_mixed_inputs_without_reserving_them() {
        let (core, _, wallet, points) = funded("mixed-preview").await;
        assert_eq!(core.preview_mixed_lock(0).await, Err(CoreError::BadAmount));
        // Even one duff over the nominal total cannot use a tail, a three-round
        // denomination, or one with an unverified InstantLock.
        assert_eq!(
            core.preview_mixed_lock(11_000_001).await,
            Err(CoreError::NotEnough)
        );
        let (coins, quote) = core.mixed_lock_choice(&wallet, 11_000_000).await.unwrap();
        assert_eq!(coins.len(), 2);
        assert!(
            points
                .iter()
                .all(|p| coins.iter().any(|u| u.outpoint == *p))
        );
        assert!(quote.exact);
        assert_eq!(quote.coins, 2);
        assert_eq!(quote.fee, evolite_chain::mixed_pay::usual_fee(2) as Duffs);
        core.chain.set_status(|s| s.masternodes = None);
        assert_eq!(core.preview_mixed_lock(11_000_000).await, Ok(quote));
        assert_eq!(
            core.mixed_lock_start(11_000_000, 0).await.err(),
            Some(CoreError::NotSynced)
        );
        core.chain.set_status(|s| s.phase = Phase::Error);
        assert_eq!(
            core.preview_mixed_lock(11_000_000).await,
            Err(CoreError::NotSynced)
        );
        assert_free(&wallet, points).await;
        drop(wallet);
        offline::close_wallet(core).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn mixed_lock_start_binds_consent_to_the_excess_one_duff_over_the_limit() {
        let (core, _, wallet, points) = funded("mixed-limit").await;
        let limit = MIXED_EXCESS_MAX;
        assert_eq!(limit, 1_000_000);
        let amount = 10_000_000 - limit;
        for (requested, excess, confirm) in [(amount, limit, false), (amount - 1, limit + 1, true)]
        {
            let quote = core.preview_mixed_lock(requested).await.unwrap();
            assert_eq!(
                quote,
                MixedLockQuote {
                    amount: requested,
                    nominal: 10_000_000,
                    exact: false,
                    excess,
                    confirm,
                    coins: 1,
                    fee: evolite_chain::mixed_pay::usual_fee(1) as Duffs,
                    exactly: Some(1_000_000),
                }
            );
            let (_, _, _, coins) = core
                .mixed_lock_start(requested, if confirm { excess } else { 0 })
                .await
                .unwrap();
            assert_eq!(coins.len(), 1);
            assert_eq!(coins[0].outpoint, points[0]);
        }
        for accepted in [0, limit, limit + 2] {
            assert_eq!(
                core.mixed_lock_start(amount - 1, accepted).await.err(),
                Some(CoreError::MixedExcess {
                    excess: limit + 1,
                    suggested: Some(1_000_000),
                })
            );
        }
        assert_free(&wallet, points).await;
        drop(wallet);
        offline::close_wallet(core).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn mixed_commands_require_consent_before_identity_and_pool_checks() {
        let (mut core, rx, wallet, points) = funded("mixed-commands").await;
        let amount = 8_999_999;
        let excess = 1_000_001;
        let busy = core.identity_busy.take().unwrap();
        for refusal in [
            core.create_identity_from_mixed(None, amount, 0).await,
            core.top_up_from_mixed(amount, excess - 1).await,
            core.shield_from_mixed(amount, excess + 1).await,
        ] {
            assert_eq!(
                refusal,
                Err(CoreError::MixedExcess {
                    excess,
                    suggested: Some(1_000_000)
                })
            );
        }
        assert_eq!(
            core.create_identity_from_mixed(None, amount, excess).await,
            Err(CoreError::NotAvailable(
                tr!("An identity is already being made").into()
            ))
        );
        assert!(core.identity_busy.is_busy());
        drop(busy);
        let reason = if cfg!(feature = "pool") {
            tr!("The private pool is still connecting — try again in a minute")
        } else {
            tr!("This build of evolite has no private pool")
        };
        assert_eq!(
            core.shield_from_mixed(amount, excess).await,
            Err(CoreError::NotAvailable(reason.into()))
        );
        assert!(!core.pool_busy.load(Ordering::Relaxed));
        assert!(rx.try_recv().is_err());

        core.spend_ask = Some(41);
        core.top_up_from_mixed(amount, excess).await.unwrap();
        let Event::Done {
            what: DoneWhat::TopUp,
            result,
            ask: Some(41),
        } = offline::next(&rx).await
        else {
            panic!("expected the pinned top-up answer");
        };
        assert_eq!(
            result,
            Err(CoreError::NotAvailable(
                tr!("Make an identity first").into()
            ))
        );
        assert!(!core.identity_busy.is_busy());
        assert_free(&wallet, points).await;
        drop(wallet);
        offline::close_wallet(core).await;
    }

    // From a real excess quote through the shown slot's signed lock. With no
    // SPV client the SDK rejects locally, before top_up_from_lock can run.
    #[tokio::test(flavor = "multi_thread")]
    async fn mixed_top_up_uses_the_shown_slot_and_returns_the_unsent_inputs() {
        let (mut core, rx, wallet, points) = funded("mixed-shown").await;
        let id = wallet.wallet_id();
        let shown = Identifier::from([9; 32]);
        let slot = 7;
        let identity = dpp::identity::Identity::V0(dpp::identity::v0::IdentityV0 {
            id: shown,
            public_keys: Default::default(),
            balance: 0,
            revision: 1,
        });
        wallet
            .state_mut()
            .await
            .identity_manager
            .add_identity(identity, slot, id, wallet.persister())
            .unwrap();
        core.shown_now = Some((id, shown));
        assert!(
            !wallet
                .state()
                .await
                .core_wallet
                .accounts
                .identity_topup
                .contains_key(&slot)
        );
        let quote = core.preview_mixed_lock(8_999_999).await.unwrap();
        assert!(quote.confirm);
        core.top_up_from_mixed(quote.amount, quote.excess)
            .await
            .unwrap();
        let Event::Done {
            what: DoneWhat::TopUp,
            result,
            ask: None,
        } = offline::next(&rx).await
        else {
            panic!("expected the shown identity's top-up answer");
        };
        let refused = platform_wallet::PlatformWalletError::TransactionBroadcast(
            "SPV broadcast not sent: client not started".into(),
        );
        assert_eq!(result, Err(CoreError::Failed(refused.to_string())));
        assert!(
            wallet
                .state()
                .await
                .core_wallet
                .accounts
                .identity_topup
                .contains_key(&slot)
        );
        assert!(!core.identity_busy.is_busy());
        assert_free(&wallet, points).await;
        drop(wallet);
        offline::close_wallet(core).await;
    }

    fn quote_of(amount: Duffs, values: &[u64]) -> MixedLockQuote {
        let pick = pick_denominations(amount as u64, values).unwrap();
        lock_quote(amount, &pick, values)
    }

    const D01: u64 = DENOMINATIONS[2];
    const D001: u64 = DENOMINATIONS[3];

    /// 0.03 from 3 × 0.01 is exact: no excess, nothing to agree to.
    #[test]
    fn an_exact_set_asks_nothing() {
        let q = quote_of(3_000_000, &[D001, D001, D001, D01]);
        assert!(q.exact && q.excess == 0 && !q.confirm && q.exactly.is_none());
        assert_eq!(q.coins, 3);
        assert!(excess_agreed(&q, 0).is_ok());
    }

    /// A10, A13: only 0.1 for 0.03 → an excess of 0.07 into the credits, asked; the exact amount
    /// below offered; agreed only with that very excess.
    #[test]
    fn an_excess_over_a_hundredth_needs_that_very_yes() {
        let q = quote_of(3_000_000, &[D01, D001]);
        assert!(!q.exact);
        assert_eq!(q.excess, 7_000_000);
        assert!(q.confirm);
        assert_eq!(
            q.exactly,
            Some(1_000_000),
            "«Exactly from denominations: 0.01»"
        );
        assert!(matches!(
            excess_agreed(&q, 0),
            Err(CoreError::MixedExcess {
                excess: 7_000_000,
                suggested: Some(1_000_000)
            })
        ));
        assert!(excess_agreed(&q, 6_999_999).is_err());
        assert!(excess_agreed(&q, 7_000_000).is_ok());
    }

    /// И7: an excess up to 0.01 goes into the credits without asking.
    #[test]
    fn a_small_excess_is_not_asked() {
        let q = quote_of(2_500_000, &[D001, D001, D001]);
        assert_eq!(q.excess, 500_000);
        assert!(!q.confirm);
        assert!(excess_agreed(&q, 0).is_ok());
    }
}

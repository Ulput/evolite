//! Identities and credits: finding them, creating and topping up, names, spending credits.

use crate::real::*;

impl Real {
    pub(in crate::real) fn pending_names(&self) -> pending::PendingNames {
        pending::PendingNames::new(self.paths.pending_names.clone())
    }

    /// What a cut-short "Create an identity" left, if anything: a lock without its identity, or
    /// an identity without the name this computer remembers for it. Nothing while one is being
    /// made: its lock exists before Platform has the identity. Nor before a complete lookup
    /// (BUG-9): the identity may sit in a slot Platform did not answer for.
    pub(in crate::real) async fn unfinished_identity(
        &self,
        wallet: &platform_wallet::PlatformWallet,
    ) -> Option<UnfinishedIdentity> {
        if self.identity_busy.is_busy() || !self.identities_complete.load(Ordering::Relaxed) {
            return None;
        }
        let names = self.pending_names().load();
        if let Some(lock) = self.chain.unfinished(wallet).await {
            return Some(UnfinishedIdentity {
                locked: Some(lock.amount as Duffs),
                name: names.get(&lock.identity_index).cloned(),
                identity: None,
            });
        }
        let slot = nameless_slot(&self.chain, wallet, &names).await?;
        let made = self.chain.nameless(wallet, slot).await;
        // BUG-243 (4): its name not seen yet may still land: not «unfinished» meanwhile.
        if let (Some(made), Some(name)) = (&made, names.get(&slot))
            && self
                .unclear
                .on_their_way(&made.to_string(Encoding::Base58), |p| {
                    claims(&p.watch, name)
                })
        {
            return None;
        }
        Some(UnfinishedIdentity {
            locked: None,
            name: names.get(&slot).cloned(),
            identity: made.map(|id| id.to_string(Encoding::Base58)),
        })
    }

    /// Finishes the unfinished identity in the background: no new lock, no new money. The
    /// answer is `Done { what: DoneWhat::Identity }`.
    pub(in crate::real) async fn resume_identity(&self) -> Result<(), CoreError> {
        let (id, keys) = self.dashpay_ready()?;
        let needed = self.fees_now(0).await.name_credits_needed();
        let Some(busy) = self.identity_busy.take() else {
            return Err(CoreError::NotAvailable(
                tr!("An identity is already being made").into(),
            ));
        };
        let chain = self.chain.clone();
        let pending = self.pending_names();
        let refresh = self.refresher();
        let (out, wake) = (self.out.clone(), self.wake.clone());
        let unclear = self.unclear.clone();
        self.answer_later("task:resume_identity", async move {
            let result = async {
                let wallet = chain.wallet(&id).await.ok_or(NOT_LOADED)?;
                let names = pending.load();
                let index = match chain.unfinished(&wallet).await {
                    Some(lock) => Some(lock.identity_index),
                    None => nameless_slot(&chain, &wallet, &names).await,
                };
                let index = index.ok_or(tr!("There is no unfinished identity"))?;
                let label = names.get(&index).map(String::as_str);
                // BUG-243 (4): a name not seen yet may still land: a new preorder only after
                // its quiet.
                if name_may_land(&chain, &wallet, index, label, &unclear).await {
                    return Err(name_may_land_text().to_string());
                }
                watch_creation(chain.clone(), wallet.clone(), index, busy.flag(), out, wake);
                if let Err(e) = chain
                    .resume_identity(&wallet, &keys, index, label, needed)
                    .await
                {
                    name_not_seen(&chain, &wallet, index, label, &e, &unclear).await;
                    return Err(e);
                }
                identity::finish_resumed(&pending, id, index)
            }
            .await
            .map_err(core_failure);
            drop(busy);
            refresh();
            Event::Done {
                what: DoneWhat::Identity,
                result,
                ask: None,
            }
        });
        Ok(())
    }

    /// What a cut-short top-up left locked on Core, if anything. Nothing while a top-up or an
    /// identity is being made: its lock exists before Platform takes it.
    pub(in crate::real) async fn unfinished_top_up(
        &self,
        wallet: &platform_wallet::PlatformWallet,
    ) -> Option<UnfinishedTopUp> {
        if self.identity_busy.is_busy() || !self.identities_found.load(Ordering::Relaxed) {
            return None;
        }
        self.chain
            .unfinished_top_up(wallet)
            .await
            .map(|lock| UnfinishedTopUp {
                locked: lock.amount as Duffs,
                awaiting_chain_lock: lock.awaiting_chain_lock,
            })
    }

    /// A cut-short top-up that still has to go to Platform (not one Platform already took and
    /// only its ChainLock is awaited): it holds back a new top-up and syncing again.
    pub(in crate::real) async fn top_up_to_finish(
        &self,
        wallet: &platform_wallet::PlatformWallet,
    ) -> bool {
        self.chain
            .unfinished_top_up(wallet)
            .await
            .is_some_and(|lock| !lock.awaiting_chain_lock)
    }

    /// Checks what can be checked at once and tops up the shown identity in the background
    /// with `amount` duffs from Core (an asset lock, then Platform). The answer is
    /// `Done { what: DoneWhat::TopUp }`.
    pub(in crate::real) async fn top_up_identity(
        &mut self,
        amount: Duffs,
    ) -> Result<(), CoreError> {
        let open = self
            .unlocked
            .as_ref()
            .ok_or(CoreError::NotAvailable(tr!("The wallet is locked").into()))?;
        let id = open.id;
        // BUG-93: the amount reaches the identity whole, Platform's fee goes on top of it; a
        // lock Platform would refuse is not made (review must 1).
        let amount = convert::top_up_lock(positive_duffs(amount)?, &self.fees_now(0).await)
            .ok_or(CoreError::BadAmount)?;
        let status = self.chain.status();
        if !coins_known(&status, true)
            || status.phase == Phase::Error
            || !self.chain.platform_ready()
        {
            return Err(CoreError::NotSynced);
        }
        let wallet = loaded(&self.chain, &id).await?;
        core_pays(&wallet, amount).await?;
        // A cut-short top-up is finished first, with the money already locked for it; one that
        // Platform already took (awaiting its ChainLock) does not hold a new one back.
        if self.top_up_to_finish(&wallet).await {
            return Err(CoreError::NotAvailable(
                tr!("First finish the stopped top-up — its money is already locked").into(),
            ));
        }
        let keys = open
            .keys
            .clone()
            .ok_or(CoreError::NotAvailable(tr!("The keys are not open").into()))?;
        let Some(busy) = self.identity_busy.take() else {
            return Err(CoreError::NotAvailable(
                tr!("An identity is already being made or topped up").into(),
            ));
        };
        let chain = self.chain.clone();
        let refresh = self.refresher();
        let journal = self.journal.clone();
        // BUG-206: the identity the screen shows when the command comes: the task checks, pays
        // and signs as it even if the choice moves while it runs, and refuses if it is gone.
        let pinned = self.shown_now(id);
        self.answer_later("task:top_up_identity", async move {
            // The identity shown at the start is the one topped up and read before and after.
            let result = match pinned_acting(&wallet, pinned).await {
                Some((_, me)) => {
                    let credits_before = chain.identity_credits(&wallet, &me, true).await;
                    let locks_before = asset_locks(&wallet).await;
                    let result = chain.top_up_identity(&wallet, &keys, &me, amount).await;
                    if let Ok(after) = &result {
                        let lock = new_lock(&locks_before, asset_locks(&wallet).await);
                        keep_added(&journal, lock, credits_before, *after);
                    }
                    result
                }
                None => Err(tr!("The wallet has no identity").to_string()),
            };
            let result = result.map(|_| ()).map_err(identity_failure);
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

    /// Checks the name at once and registers it for the shown identity in the background (one
    /// more DPNS name, paid from its credits). The answer is `Done { what: DoneWhat::Name }`.
    /// A contested name (FEAT-0021) is claimed into its masternode vote: `contest_fund` is the fund
    /// agreed to in the review, and the claim is kept in `name-requests.json`.
    pub(in crate::real) async fn add_name(
        &self,
        name: &str,
        contest_fund: Option<Duffs>,
        link: Option<String>,
    ) -> Result<(), CoreError> {
        let label = dpns::label(name)?;
        if dpns::is_contested(&label) {
            let link = link
                .map(|l| dpns::identity_link(&l))
                .transpose()
                .map_err(link_refused)?;
            return self.claim_name(label, contest_fund, link).await;
        }
        let needed = self.fees_now(0).await.name_credits_needed();
        let (id, keys) = self.dashpay_ready()?;
        let Some(busy) = self.identity_busy.take() else {
            return Err(CoreError::NotAvailable(
                tr!("An identity is already being made or topped up").into(),
            ));
        };
        let chain = self.chain.clone();
        let refresh = self.refresher();
        let journal = self.journal.clone();
        let unclear = self.unclear.clone();
        // BUG-206: the identity the screen shows when the command comes: the task checks, pays
        // and signs as it even if the choice moves while it runs, and refuses if it is gone.
        let pinned = self.shown_now(id);
        self.answer_later("task:add_name", async move {
            let result = async {
                let wallet = chain
                    .wallet(&id)
                    .await
                    .ok_or_else(|| identity_failure(NOT_LOADED.to_string()))?;
                let (acting, me) = pinned_acting(&wallet, pinned).await.ok_or_else(|| {
                    identity_failure(tr!("The wallet has no identity").to_string())
                })?;
                // BUG-243 (1), BUG-363 (review 2026-12-02 M4): an earlier request of this name
                // not known to have gone through may still land — asked before «free?»: read
                // meanwhile it says «taken» of the person's own name.
                if unclear.on_their_way(&acting, |p| claims(&p.watch, &label)) {
                    return Err(name_on_its_way());
                }
                let free = {
                    let label = label.clone();
                    super::names::within(&chain, |c| async move { c.name_available(&label).await })
                };
                match free.await {
                    Ok(true) => {}
                    Ok(false) => {
                        return Err(CoreError::NotAvailable(format!(
                            tr!("The name @{label} is already taken"),
                            label = label
                        )));
                    }
                    Err(e) => return Err(read_failure(e)),
                }
                {
                    let before = chain.identity_credits(&wallet, &me, false).await;
                    if let Err(e) = chain
                        .add_name(&wallet, &keys, &me, &label, needed, None)
                        .await
                    {
                        if sent::refused_before(&e) {
                            return Err(identity_failure(e));
                        }
                        // BUG-363: sent, outcome not known — «Unclear», never «failed»: kept
                        // for the read that shows it, and a repeat waits its quiet.
                        return Err(unclear.not_seen(sent::Pending::new(
                            acting.clone(),
                            sent::Watch::Name {
                                label: label.clone(),
                            },
                            None,
                            before,
                            Some(acting.clone()),
                        )));
                    }
                    // In the history, with what it cost: the next name is estimated from it.
                    let after = chain.identity_credits(&wallet, &me, true).await;
                    journal.add(journal::Entry {
                        at: now(),
                        what: journal::What::Name {
                            label: label.clone(),
                        },
                        spent: write_cost(before, after).0,
                        cost_known: write_cost(before, after).1,
                        moved: 0,
                        identity: Some(acting),
                        ..Default::default()
                    });
                    Ok::<(), CoreError>(())
                }
            }
            .await;
            drop(busy);
            refresh();
            Event::Done {
                what: DoneWhat::Name,
                result,
                ask: None,
            }
        });
        Ok(())
    }

    /// Claims a contested name for the shown identity (FEAT-0021) in the background: the domain
    /// and the proved vote state are read first, and nothing is sent for a name that cannot be
    /// claimed, for a fund above the one agreed to (R-2) or for credits short of the write and the
    /// fund (R-3, BUG-97). A write that fails is looked for in the vote before it is called a
    /// failure (R-4): the claim may be in, and asking again would pay twice. Kept in
    /// `name-requests.json` once in. `link` (АРХ-6), checked already, is written after the claim
    /// as a document of its own; if that write fails the claim stays in and the request keeps the
    /// link «not written» for its retry, which pays only the link (AC-T12).
    async fn claim_name(
        &self,
        label: String,
        agreed: Option<Duffs>,
        link: Option<String>,
    ) -> Result<(), CoreError> {
        let fees = self.fees_now(0).await;
        let (id, keys) = self.dashpay_ready()?;
        let Some(busy) = self.identity_busy.take() else {
            return Err(CoreError::NotAvailable(
                tr!("An identity is already being made or topped up").into(),
            ));
        };
        let chain = self.chain.clone();
        let refresh = self.refresher();
        let journal = self.journal.clone();
        let requests = self.name_requests.clone();
        let names_stale = self.names_stale.clone();
        let unclear = self.unclear.clone();
        // BUG-206: the identity the screen shows when the command comes: the task checks, pays
        // and signs as it even if the choice moves while it runs, and refuses if it is gone.
        let pinned = self.shown_now(id);
        self.answer_later("task:claim_name", async move {
            let result = async {
                let wallet = chain
                    .wallet(&id)
                    .await
                    .ok_or(CoreError::Failed(NOT_LOADED.into()))?;
                let (shown, me) =
                    pinned_acting(&wallet, pinned)
                        .await
                        .ok_or(CoreError::NotAvailable(
                            tr!("Make an identity first").into(),
                        ))?;
                // BUG-243 (1): an earlier claim of this name not known to have gone through may
                // still land; a read of the contest meanwhile may not show it yet. Paid again now,
                // preorder, domain and fund would go twice.
                if unclear.on_their_way(&shown, |p| claims(&p.watch, &label)) {
                    return Err(name_on_its_way());
                }
                let ids = wallet_identity_ids(&wallet).await;
                // TECH-read-deadlines: within a limit, said as every read.
                let contest_now = || {
                    let label = label.clone();
                    super::names::within(&chain, |c| async move { c.contest(&label).await })
                };
                let awarded = {
                    let label = label.clone();
                    super::names::within(&chain, |c| async move { c.name_awarded(&label).await })
                }
                .await
                .map_err(read_failure)?;
                let (contest, fund_now) = contest_now().await.map_err(read_failure)?;
                let check = name_requests::classify(
                    &label,
                    awarded,
                    Some(&contest),
                    &shown,
                    &ids,
                    now(),
                    (fees.name_join_secs, fees.name_vote_secs),
                );
                name_requests::judge_claim(check, fund_now, agreed)?;
                // The write, the fund and the link's write, all from the credits before the first
                // transition (R-3; АРХ-6: the link's line is in the review).
                let link_cost = if link.is_some() {
                    fees.document_write
                } else {
                    0
                };
                let needed = fees.name_credits_needed() + fund_now + link_cost;
                let before = chain.identity_credits(&wallet, &me, false).await;
                let sent = chain
                    .add_name(&wallet, &keys, &me, &label, needed, Some(fund_now))
                    .await;
                let (contest, _) = match sent {
                    Ok(()) => contest_now().await.unwrap_or((contest, fund_now)),
                    // Refused before it went out: it did not happen.
                    Err(e) if sent::refused_before(&e) => return Err(identity_failure(e)),
                    Err(e) => {
                        // R-4: in the vote after all? Then it is in. BUG-243 (1): not seen by one
                        // read is not «not in» — a node a few blocks behind does not show it yet.
                        // Not known: kept, and a claim of the name waits its quiet.
                        let again = contest_now().await.ok();
                        match again {
                            Some((c, f)) if c.contenders.iter().any(|x| x.identity == shown) => {
                                (c, f)
                            }
                            _ => {
                                crate::diag::platform_failed("claim_name", &format!("{e:?}"));
                                return Err(unclear.not_seen(sent::Pending::new(
                                    shown.clone(),
                                    sent::Watch::Name {
                                        label: label.clone(),
                                    },
                                    None,
                                    before,
                                    Some(shown.clone()),
                                )));
                            }
                        }
                    }
                };
                requests
                    .put(name_requests::NameRequest::new(
                        &shown,
                        &label,
                        &contest,
                        fund_now,
                        now(),
                        fees.name_join_secs,
                        fees.name_vote_secs,
                    ))
                    .map_err(CoreError::Failed)?;
                names_stale.notify_one();
                // The link, after the claim (АРХ-6): its failure leaves the claim in.
                if let Some(url) = &link {
                    // r2 Should 3: as the identity whose claim this is.
                    let written = match Identifier::from_string(&shown, Encoding::Base58) {
                        Ok(as_identity) => match chain
                            .write_identity_link(&wallet, &keys, &as_identity, &label, Some(url))
                            .await
                        {
                            Ok(()) => true,
                            // BUG-243 (2): an error after it went out — the link may be written;
                            // a retry meanwhile would find nothing yet and create a second one.
                            Err(e) if !sent::refused_before(&e) => {
                                let _ = unclear.not_seen(sent::Pending::new(
                                    shown.clone(),
                                    sent::Watch::Link {
                                        label: label.clone(),
                                    },
                                    None,
                                    None,
                                    Some(shown.clone()),
                                ));
                                false
                            }
                            Err(_) => false,
                        },
                        Err(_) => false,
                    };
                    let _ = requests.update(&shown, &label, |r| {
                        r.link = Some(url.clone());
                        r.link_written = written;
                    });
                }
                let after = chain.identity_credits(&wallet, &me, true).await;
                journal.add(journal::Entry {
                    at: now(),
                    // A claim, not a name got: History says so, and the next regular name is not
                    // priced from it, the fund in it (FEAT-0021).
                    what: journal::What::NameClaim {
                        label: label.clone(),
                    },
                    spent: write_cost(before, after).0,
                    cost_known: write_cost(before, after).1,
                    // BUG-190/191: the fund goes into the vote, it is no fee: the line's fee is
                    // the writes alone (preorder, domain, the link), what the form estimated.
                    moved: fund_now,
                    identity: Some(shown),
                    ..Default::default()
                });
                Ok(())
            }
            .await;
            drop(busy);
            refresh();
            Event::Done {
                what: DoneWhat::Name,
                result,
                ask: None,
            }
        });
        Ok(())
    }

    /// The link «where my identity is confirmed» of the shown identity's claim on `label`
    /// written, changed or (`None`) removed in the background (FEAT-0021 АРХ-6, AC-T12): the
    /// retry of one not written, or a change during the vote. Only a claim this wallet keeps;
    /// the credits are checked for the write; no fund is ever paid here.
    pub(in crate::real) async fn set_name_link(
        &self,
        label: String,
        url: Option<String>,
    ) -> Result<(), CoreError> {
        let url = url
            .map(|l| dpns::identity_link(&l))
            .transpose()
            .map_err(link_refused)?;
        // r2 Should 1: the network's identityVerify indices are not unique, so two writes at
        // once would both find nothing, both create, and pay twice. One at a time, as a claim;
        // taken first, so a write running refuses the next before anything else.
        let Some(busy) = self.identity_busy.take() else {
            return Err(super::identity_keys::identity_busy());
        };
        let (id, keys) = match self.dashpay_ready() {
            Ok(ready) => ready,
            Err(e) => {
                drop(busy);
                return Err(e);
            }
        };
        let journal = self.journal.clone();
        let requests = self.name_requests.clone();
        let chain = self.chain.clone();
        let refresh = self.refresher();
        let unclear = self.unclear.clone();
        // BUG-206: the identity the screen shows when the command comes: the task checks, pays
        // and signs as it even if the choice moves while it runs, and refuses if it is gone.
        let pinned = self.shown_now(id);
        self.answer_later("task:set_name_link", async move {
            let result = async {
                let wallet = chain
                    .wallet(&id)
                    .await
                    .ok_or(CoreError::Failed(NOT_LOADED.into()))?;
                let (shown, as_identity) =
                    pinned_acting(&wallet, pinned)
                        .await
                        .ok_or(CoreError::NotAvailable(
                            tr!("Make an identity first").into(),
                        ))?;
                let ours = requests
                    .load()
                    .into_iter()
                    .any(|r| r.identity == shown && name_requests::same_name(&r.label, &label));
                if !ours {
                    return Err(CoreError::NameNotFound);
                }
                // BUG-243 (2): the network's identityVerify indices are not unique: an earlier
                // link not known to have gone through, not found yet by a node behind, would be
                // created again and paid twice. It waits its quiet first.
                if unclear.on_their_way(&shown, |p| links(&p.watch, &label)) {
                    return Err(link_on_its_way());
                }
                // r2 Should 3: signed as the identity checked above, not whichever is shown by
                // the time of the write.
                let before = chain.identity_credits(&wallet, &as_identity, false).await;
                match chain
                    .write_identity_link(&wallet, &keys, &as_identity, &label, url.as_deref())
                    .await
                {
                    Ok(()) => {}
                    Err(e) if sent::refused_before(&e) => return Err(identity_failure(e)),
                    Err(_) => {
                        return Err(unclear.not_seen(sent::Pending::new(
                            shown.clone(),
                            sent::Watch::Link {
                                label: label.clone(),
                            },
                            None,
                            before,
                            Some(shown.clone()),
                        )));
                    }
                }
                let _ = requests.update(&shown, &label, |r| {
                    r.link_written = url.is_some();
                    r.link = url.clone();
                });
                // r2 Should 2 (BUG-145): every spend of credits has its line with what it cost.
                let after = chain.identity_credits(&wallet, &as_identity, true).await;
                journal.add(journal::Entry {
                    at: now(),
                    what: journal::What::NameLink {
                        label: label.clone(),
                        removed: url.is_none(),
                    },
                    spent: write_cost(before, after).0,
                    cost_known: write_cost(before, after).1,
                    moved: 0,
                    identity: Some(shown),
                    ..Default::default()
                });
                Ok(())
            }
            .await;
            drop(busy);
            refresh();
            Event::Done {
                what: DoneWhat::Name,
                result,
                ask: None,
            }
        });
        Ok(())
    }

    /// «Hide» on a lost or blocked name (FEAT-0021 R-12, AC-T18): written at once, no password;
    /// another identity's or a name not lost or blocked is refused and nothing is written.
    pub(in crate::real) fn hide_name_request(
        &self,
        identity: &str,
        label: &str,
    ) -> Result<(), CoreError> {
        let requests = self.name_requests.clone();
        match requests.hide(identity, label) {
            Ok(true) => Ok(()),
            Ok(false) => Err(CoreError::NameNotFound),
            Err(e) => Err(CoreError::Failed(e)),
        }
    }

    /// Finishes the cut-short top-up in the background with the lock already made: no new
    /// money. The answer is `Done { what: DoneWhat::TopUp }`.
    pub(in crate::real) fn resume_top_up(&self) -> Result<(), CoreError> {
        let (id, keys) = self.dashpay_ready()?;
        let Some(busy) = self.identity_busy.take() else {
            return Err(CoreError::NotAvailable(
                tr!("An identity is already being made or topped up").into(),
            ));
        };
        let chain = self.chain.clone();
        let refresh = self.refresher();
        let journal = self.journal.clone();
        self.answer_later("task:resume_top_up", async move {
            let result = async {
                let wallet = chain.wallet(&id).await.ok_or(NOT_LOADED)?;
                // The lock's own identity, which need not be the one worked as: it is the one
                // credited, and with a shown identity's balance the amount would be wrong.
                let unfinished = chain.unfinished_top_up(&wallet).await;
                let owner = match &unfinished {
                    Some(lock) => {
                        let state = wallet.state().await;
                        lock_owner(
                            state
                                .identity_manager
                                .managed_identities()
                                .filter(|m| m.wallet_id == Some(id))
                                .map(|m| (m.identity_index, m.identity.id())),
                            lock.identity_index,
                        )
                    }
                    None => None,
                };
                let credits_before = match &owner {
                    Some(owner) => chain.identity_credits(&wallet, owner, true).await,
                    None => None,
                };
                let lock = unfinished.map(|l| l.out_point.txid.to_string());
                let after = chain.resume_top_up(&wallet, &keys).await?;
                keep_added(&journal, lock, credits_before, after);
                Ok::<u64, String>(after)
            }
            .await
            .map(|_| ())
            .map_err(identity_failure);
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

    /// Credits of the wallet's identity to `to`: `@name` (a transfer to that identity), a
    /// Platform address `tdash1…` (credits stay on Platform) or a Core address (a withdrawal,
    /// paid out on Core later). Signed and sent in the background; the answer is `Event::Sent`
    /// with no txid (Platform proves the transition itself).
    pub(in crate::real) fn send_credits(
        &self,
        payment: u64,
        id: WalletId,
        to: &str,
        amount: Duffs,
        kept: Kept,
    ) -> Result<(), CoreError> {
        let credits = positive_credits(amount)?;
        let to = to.trim();
        enum To {
            Name(String),
            Ready(CreditPayee),
        }
        // And how the history will say it.
        let (to, what) = if to.starts_with('@') {
            let label = dpns::label(to)?;
            let what = journal::What::Credits {
                to: format!("@{label}"),
            };
            (To::Name(label), what)
        } else if let Ok(address) = PlatformAddress::from_bech32m_string(to) {
            // The same key's address on the other network is not where the person meant.
            if !platform_address_here(to) {
                return Err(CoreError::BadAddress);
            }
            let what = journal::What::Credits { to: to.to_owned() };
            (To::Ready(CreditPayee::Platform(address)), what)
        } else {
            let address = payee(to)?
                .require_network(crate::network::dash())
                .map_err(|_| CoreError::BadAddress)?;
            let what = journal::What::Withdrawal {
                to: address.to_string(),
            };
            (To::Ready(CreditPayee::Core(address)), what)
        };
        if !self.chain.platform_ready() {
            return Err(CoreError::NotSynced);
        }
        let keys = self
            .unlocked
            .as_ref()
            .and_then(|open| open.keys.clone())
            .ok_or(CoreError::NotAvailable(tr!("The keys are not open").into()))?;
        let chain = self.chain.clone();
        let dirty = self.dirty.clone();
        let journal = self.journal.clone();
        let notes = self.notes.clone();
        // In the history from now on, as "being sent", until the journal has its line (BUG-12).
        let sending = self.platform_sending.clone();
        let key = sending.lock().unwrap_or_else(|e| e.into_inner()).start(
            platform_sending::credits_line(&what),
            amount,
            now(),
        );
        // BUG-206: the identity the screen shows when the command comes: the task checks, pays
        // and signs as it even if the choice moves while it runs, and refuses if it is gone.
        let pinned = self.shown_now(id);
        let unclear = self.unclear.clone();
        let out = self.out.clone();
        self.answer_later("task:send_credits", async move {
            let result = async {
                let wallet = loaded(&chain, &id).await?;
                let (acting, me) =
                    pinned_acting(&wallet, pinned)
                        .await
                        .ok_or(CoreError::NotAvailable(
                            tr!("The wallet has no identity").into(),
                        ))?;
                // BUG-363: an earlier payment of this identity not known to have gone through
                // may still land: another now, signed with the next nonce, could pay twice.
                if unclear.credits_on_their_way(&acting) {
                    return Err(sent::payment_on_its_way());
                }
                let before = chain.identity_credits(&wallet, &me, false).await;
                let payee = match to {
                    To::Ready(payee) => payee,
                    To::Name(label) => match super::names::within(&chain, |c| async move {
                        c.resolve_name(&label).await
                    })
                    .await
                    {
                        Ok(Some(id)) => CreditPayee::Identity(
                            Identifier::from_string(&id, Encoding::Base58)
                                .map_err(|e| CoreError::Failed(e.to_string()))?,
                        ),
                        Ok(None) => return Err(CoreError::NameNotFound),
                        Err(e) => return Err(read_failure(e)),
                    },
                };
                // BUG-363 (code review 2026-12-02 H1): by the one rule (TECH-after-send-outcome).
                // An error after the send is not «failed»: the credits read again, proved, lower
                // by the amount show it done; else it is not known — kept, its late answer writes
                // its line, and a repeat waits its quiet.
                // FEAT-0066: signed here and kept, not inside platform-wallet: sent again it is
                // these very bytes, its nonce the same — at most one lands. A failure to sign
                // is a refusal before anything went out.
                let held = Arc::new(
                    chain
                        .sign_credits(&wallet, &keys, &me, payee, credits)
                        .await
                        .map_err(dashpay_failure)?,
                );
                let send = {
                    let (chain, wallet, held) = (chain.clone(), wallet.clone(), held.clone());
                    async move { chain.broadcast_held(&wallet, &held).await }
                };
                let outcome = sent::run(
                    send,
                    sent::SEND_WAIT,
                    |e: &String| sent::refused_before(e),
                    || async { chain.identity_credits(&wallet, &me, true).await },
                    |now: &u64| sent::credits_down(before, *now, credits),
                )
                .await;
                match outcome {
                    sent::Outcome::Done(()) | sent::Outcome::Shown(_) => {}
                    sent::Outcome::Refused(e) => return Err(dashpay_failure(e)),
                    sent::Outcome::Unclear { late } => {
                        let pending = sent::Pending::new(
                            acting.clone(),
                            sent::Watch::Credits,
                            None,
                            before,
                            Some(acting.clone()),
                        )
                        .holding(held.clone());
                        // Its History line, once: by its late answer or by the proofs.
                        let line = {
                            let (chain, wallet, what) =
                                (chain.clone(), wallet.clone(), what.clone());
                            move |p: sent::Pending| {
                                let (chain, wallet, what) =
                                    (chain.clone(), wallet.clone(), what.clone());
                                async move {
                                    let after = chain.identity_credits(&wallet, &me, true).await;
                                    journal::Entry {
                                        at: now(),
                                        what,
                                        spent: spent_credits(p.before, after).unwrap_or(amount),
                                        moved: amount,
                                        identity: p.acting,
                                        ..Default::default()
                                    }
                                }
                            }
                        };
                        let late_line = line.clone();
                        let (ticket, unknown) = unclear.not_known_ticket(
                            pending,
                            late,
                            journal.clone(),
                            move |(), p| late_line(p),
                        );
                        // FEAT-0066: judged by the network's proofs from now.
                        unclear.settle_held(
                            sent::Settling {
                                ticket,
                                payment,
                                side: Arc::new(sent::OnChain {
                                    chain: chain.clone(),
                                    wallet: wallet.clone(),
                                }),
                                journal: journal.clone(),
                                out,
                                every: sent::JUDGE_EVERY,
                            },
                            move |p| {
                                let line = line.clone();
                                async move { Some(line(p).await) }
                            },
                        );
                        return Err(unknown);
                    }
                }
                // `send_credits` read the balance back: the difference is the amount and fee.
                let after = chain.identity_credits(&wallet, &me, false).await;
                let line = journal.add(journal::Entry {
                    at: now(),
                    what,
                    spent: spent_credits(before, after).unwrap_or(amount),
                    moved: amount,
                    identity: Some(acting),
                    ..Default::default()
                });
                // The journal's line is the transfer's for good: its note goes there (AC-T3).
                if let Some(line) = line.filter(|_| !kept.is_empty()) {
                    let key = format!("platform:{line:016x}");
                    keep_note(notes, move |n| kept.into_notes(n, &key)).await;
                }
                Ok::<(), CoreError>(())
            }
            .await
            .map(|()| SentPayment {
                txid: String::new(),
                amount,
                fee: 0,
                relayed: true,
            });
            // BUG-363: not known is maybe taken — «being sent» stays until its line comes.
            sending.lock().unwrap_or_else(|e| e.into_inner()).answered(
                key,
                matches!(result, Ok(_) | Err(CoreError::Unclear)),
                now(),
            );
            dirty.store(true, Ordering::Relaxed);
            Event::Sent {
                id: payment,
                result,
            }
        });
        Ok(())
    }

    /// Looks for the phrase's identities in the background once proofs can be checked; what is
    /// found goes to the store and so into the next snapshot. A failed try is made again after
    /// 10 s, then less and less often (up to 5 min), while this unlock lasts; so is a pass with
    /// slots or names missing (BUG-9), though what it found is shown and its balances kept
    /// fresh at once. A newer search (`FindIdentities`) or locking stops this one, and its keys
    /// go with it; a complete pass lets them go too.
    pub(in crate::real) fn discover_identities(&self) {
        let Some((id, Some(keys))) = self.unlocked.as_ref().map(|o| (o.id, o.keys.clone())) else {
            return;
        };
        let run = self.discovery_run.fetch_add(1, Ordering::Relaxed) + 1;
        // SYNC-2 r1 Should: the old run's balances loop, asleep on the same Notify, wakes now and
        // ends; a later notify_one then wakes this run's loop, not the old one.
        self.balances_stale.notify_waiters();
        let current = self.discovery_run.clone();
        let chain = self.chain.clone();
        let search = self.identity_search.clone();
        let found = self.identities_found.clone();
        let read = self.identities_read.clone();
        let complete = self.identities_complete.clone();
        let refresh = self.refresher();
        let budgets = super::app_connect2::AppBudgets {
            apps: self.apps.clone(),
            reads: self.app_reads.clone(),
            journal: self.journal.clone(),
        };
        let stale = self.balances_stale.clone();
        let names_stale = self.names_stale.clone();
        let names_path = self.name_requests.clone();
        let out = self.out.clone();
        let names_journal = self.journal.clone();
        let identity_links = self.identity_links.clone();
        let mainnet = crate::network::current() == evolite_api::Network::Mainnet;
        let works = self.works.clone();
        // A new search: the credits are checked again, all of them (BUG-115).
        let checked = self.credits_checked.clone();
        checked.store(false, Ordering::Relaxed);
        let failed = self.credits_failed.clone();
        let all_asked = self.credits_all_asked.clone();
        super::super::snapshot::forget_credits_failure(&failed);
        found.store(false, Ordering::Relaxed);
        complete.store(false, Ordering::Relaxed);
        set_search(&search, IdentitySearch::Searching);
        refresh();
        let task = tokio::spawn(async move {
            let live = move || current.load(Ordering::Relaxed) == run;
            turn::timed("gate_identities", chain.until_platform_ready()).await;
            // SYNC-2: the balances loop runs once, started by whichever comes first: the
            // identities the store has (now), or the search finding the first one.
            let balances_started = Arc::new(AtomicBool::new(false));
            let start_balances = {
                let (chain, live, stale, checked, failed, all_asked, refresh, budgets, works) = (
                    chain.clone(),
                    live.clone(),
                    stale.clone(),
                    checked.clone(),
                    failed.clone(),
                    all_asked.clone(),
                    refresh.clone(),
                    budgets.clone(),
                    works.clone(),
                );
                let started = balances_started.clone();
                move || {
                    if !started.swap(true, Ordering::Relaxed) {
                        tokio::spawn(keep_balances_fresh(
                            chain.clone(),
                            id,
                            live.clone(),
                            stale.clone(),
                            (checked.clone(), failed.clone(), all_asked.clone()),
                            refresh.clone(),
                            budgets.clone(),
                            works.clone(),
                        ));
                    }
                }
            };
            // BUG-175: the identities known already are read again once, at the unlock, a switch
            // and «Search again»: their revision and keys may have changed elsewhere. SYNC-2: in
            // a task of its own, beside the search, and their balances at once, not after it.
            if live()
                && let Some(wallet) = chain.wallet(&id).await
            {
                if !wallet_identity_ids(&wallet).await.is_empty() {
                    start_balances();
                }
                let (chain, refresh, read) = (chain.clone(), refresh.clone(), read.clone());
                tokio::spawn(async move {
                    let (done, failed) = chain.refresh_known_identities_read(&wallet).await;
                    // BUG-338 r1: those not read say so, not «waiting».
                    crate::real::note_identities_failed(
                        &read,
                        failed.iter().map(|id| id.to_string(Encoding::Base58)),
                    );
                    if !failed.is_empty() {
                        // AC-T4: one line, no id; what was known stays.
                        crate::diag::platform_failed("identity_refresh", "failed");
                    }
                    // BUG-338: those read are «checked» from now on.
                    crate::real::note_identities_read(
                        &read,
                        done.iter().map(|id| id.to_string(Encoding::Base58)),
                    );
                    refresh();
                });
            }
            let mut pause = DISCOVERY_RETRY;
            let mut names_read = std::collections::HashSet::new();
            while live() {
                let result = match chain.wallet(&id).await {
                    Some(wallet) => {
                        // The pass, not the pause after it (BUG-137).
                        let _working = works.start(PlatformWork::Identities);
                        let pass = chain.discover_identities_again(&wallet, &keys, &mut names_read);
                        turn::timed("identity_search_pass", pass).await
                    }
                    None => Err(tr!("the wallet is not loaded yet").into()),
                };
                if !live() {
                    break;
                }
                let was_found = found.load(Ordering::Relaxed);
                // Every slot answered is enough for the unfinished lock (BUG-9 r2 should-1):
                // names still missing are read on the next pass. Once answered, it stays so
                // for this search.
                if result.as_ref().is_ok_and(|d| d.slots_complete) {
                    complete.store(true, Ordering::Relaxed);
                    // SYNC-0: the identities and their names, as the network has them.
                    crate::diag::fresh("identities", "network");
                    crate::diag::fresh("names", "network");
                }
                let step = discovery_step(result, was_found);
                set_search(&search, step.status);
                if step.found && !was_found {
                    found.store(true, Ordering::Relaxed);
                    // Unless the store's identities started it already (SYNC-2).
                    start_balances();
                    // FEAT-0021 AC-T13: whether this network offers the link of a claim.
                    let (links_chain, links) = (chain.clone(), identity_links.clone());
                    tokio::spawn(async move {
                        if let Ok(Some(_)) = links_chain.identity_verify_contract().await {
                            links.store(true, Ordering::Relaxed);
                        }
                    });
                    tokio::spawn(super::name_contests::keep_name_requests_fresh(
                        chain.clone(),
                        id,
                        live.clone(),
                        super::name_contests::NamePoll {
                            requests: names_path.clone(),
                            out: out.clone(),
                            journal: names_journal.clone(),
                            mainnet,
                            wake: names_stale.clone(),
                        },
                        refresh.clone(),
                    ));
                }
                refresh();
                if !step.again {
                    // The keys are not needed to read balances: let them go now.
                    return;
                }
                // A second at a time, so a lock or a newer search ends the wait at once.
                let until = tokio::time::Instant::now() + pause;
                while live() && tokio::time::Instant::now() < until {
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
                pause = (pause * 2).min(DISCOVERY_RETRY_MAX);
            }
        });
        // SEC-6: the keys go with the lock, not after the pass under way.
        self.keyed_tasks
            .add(super::keyed::IDENTITIES, task.abort_handle());
    }

    /// Checks what can be checked at once and starts the identity in the background: the name
    /// check, the asset lock ([`convert::identity_lock`]: `top_up`, the name and the
    /// creation), the identity and its name take a minute or more. The answer is
    /// `Done { what: DoneWhat::Identity }`.
    pub(in crate::real) async fn create_identity(
        &mut self,
        name: Option<&str>,
        top_up: Duffs,
    ) -> Result<(), CoreError> {
        let open = self
            .unlocked
            .as_ref()
            .ok_or(CoreError::NotAvailable(tr!("The wallet is locked").into()))?;
        let id = open.id;
        let label = identity::new_identity_label(name)?;
        let top_up = positive_duffs(top_up)?;
        // The name and the identity's creation at the fees the form showed (BUG-54).
        // Below Platform's least lock it would be refused and its DASH stay locked: not made
        // (review r1 must; the form says how much at least).
        let fees = self.fees_now(0).await;
        // FEAT-0048 r1 Should 2: from Core only in the «Advanced» mode, or as the
        // fallback while the pool cannot create (FEAT-0040's hidden-is-off).
        if !self.advanced_features && self.pool_creates_identities(&fees) {
            return Err(CoreError::NotAvailable(evolite_common::ADVANCED_OFF.into()));
        }
        let needed = fees.name_credits_needed();
        let amount =
            convert::identity_lock(top_up, &fees, label.is_some()).ok_or(CoreError::BadAmount)?;
        let status = self.chain.status();
        if !coins_known(&status, true)
            || status.phase == Phase::Error
            || !self.chain.platform_ready()
        {
            return Err(CoreError::NotSynced);
        }
        let wallet = loaded(&self.chain, &id).await?;
        core_pays(&wallet, amount).await?;
        // A cut-short identity is finished first, with the money already locked for it.
        if self.unfinished_identity(&wallet).await.is_some() {
            return Err(CoreError::NotAvailable(
                tr!("First finish the stopped identity — its money is already locked").into(),
            ));
        }
        // FEAT-0048: its slot may already hold the identity from the pool.
        if self.pool_identity_waiting() {
            return Err(CoreError::NotAvailable(
                tr!("The identity from the pool is still being checked — wait for its outcome")
                    .into(),
            ));
        }
        let keys = open
            .keys
            .clone()
            .ok_or(CoreError::NotAvailable(tr!("The keys are not open").into()))?;
        let Some(busy) = self.identity_busy.take() else {
            return Err(CoreError::NotAvailable(
                tr!("An identity is already being made").into(),
            ));
        };
        let chain = self.chain.clone();
        let dirty = self.dirty.clone();
        let pending = self.pending_names();
        let (out, wake) = (self.out.clone(), self.wake.clone());
        let unclear = self.unclear.clone();
        self.answer_later("task:create_identity", async move {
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
                    watch_creation(chain.clone(), wallet.clone(), index, busy.flag(), out, wake);
                    // The name is kept before any money moves: a run cut short is finished
                    // with it (ResumeIdentity). Without a name nothing is kept, or the
                    // nameless identity would look cut short for ever (R-7, `nameless_slot`).
                    identity::remember_name(&pending, index, label.as_deref())?;
                    if let Err(e) = chain
                        .create_identity(&wallet, &keys, index, label.as_deref(), amount, needed)
                        .await
                    {
                        // BUG-243 (4): the identity made, its name's error may have come after
                        // it went out: not «unfinished» until its quiet ends.
                        name_not_seen(&chain, &wallet, index, label.as_deref(), &e, &unclear).await;
                        return Err(e);
                    }
                    pending.remove(index)?;
                    Ok(index)
                }
                .await
                .map_err(core_failure),
            };
            // The new identity is the one actions go from (analyst-44); on a failure the
            // choice stays.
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

    /// Makes `id` the identity the wallet works as.
    pub(in crate::real) async fn choose_identity(&mut self, id: String) -> (Option<Event>, bool) {
        if let Some(open) = &self.unlocked
            && let Some(wallet) = self.chain.wallet(&open.id).await
        {
            let slot = {
                let state = wallet.state().await;
                state
                    .identity_manager
                    .managed_identities()
                    .find(|m| {
                        m.wallet_id == Some(open.id)
                            && m.identity.id().to_string(Encoding::Base58) == id
                    })
                    .and_then(|m| m.identity_index)
            };
            if let Some(slot) = slot {
                chain::choose_identity(open.id, slot);
                // The contacts, NFTs and names of the other identity come next, and
                // its credits as Platform has them now.
                self.contacts.clear();
                // FEAT-0057 П3: the other identity's credits' failure is not this one's.
                super::super::snapshot::forget_credits_failure(&self.credits_failed);
                self.balances_stale.notify_one();
            }
        }
        (None, true)
    }
}

/// The steps of an identity's creation for "What happens": read once a second from the
/// lock platform-wallet tracks for slot `index`, sent as `Progress { what: "identity" }` (the
/// step out of four) whenever it changes, until the creation ends (`busy` goes down).
pub(in crate::real) fn watch_creation(
    chain: Arc<Chain>,
    wallet: Arc<platform_wallet::PlatformWallet>,
    index: u32,
    busy: crate::real::busy::BusyFlag,
    out: Sender<Event>,
    wake: Arc<dyn Fn() + Send + Sync>,
) {
    tokio::spawn(async move {
        let mut last = 0;
        while busy.is_busy() {
            let step = chain.creation_step(&wallet, index).await;
            if step != last {
                last = step;
                let _ = out.send(Event::Progress {
                    what: "identity",
                    fraction: step as f32 / 4.0,
                });
                wake();
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    });
}

/// What a Platform write took from the identity's credits, in duffs (1 duff = 1000 credits),
/// when both balances are known and it went down.
/// BUG-303: whole duffs of each balance, as the screens show them (and as the apps' line,
/// `app_spent_step`), not of the difference: lines that add up to the screens' change, never
/// 1 duff off.
/// The same rule as [`write_cost`], whose answer it is when that cost is known and above zero.
pub(in crate::real) fn spent_credits(before: Option<u64>, after: Option<u64>) -> Option<Duffs> {
    match write_cost(before, after) {
        (spent, true) if spent > 0 => Some(spent),
        _ => None,
    }
}

/// TECH-bug-prevention (TEAM.md §8d-4): what a Platform write took from the identity's credits,
/// in duffs, and whether that is known. Both balances read and the credits went down: their
/// difference, known. Either read failed, or the credits did not go down: `(0, false)` — «cost
/// not known», never a write that looks free.
///
/// BUG-303: whole duffs of each balance, as the screens show them, not of the difference — the
/// one rule for every own line ([`own_line`], [`spent_credits`]); batch 73 found the two paths
/// apart (6 against 7 duffs for 0.00005000 → 0.00004993).
///
/// Credits that went **up** across the write mean credits came in meanwhile (a top-up, a
/// transfer to it): what the write took is then not known, `(0, false)`, not «free».
///
/// BUG-297: the same credits on both sides are not «free» either — a Platform write always
/// takes some; the read after it did not see it yet (Platform's node behind, a refresh that
/// failed). A contact request read as «0.0000 DASH» in History: now «cost not known».
pub(in crate::real) fn write_cost(before: Option<u64>, after: Option<u64>) -> (Duffs, bool) {
    match (before, after) {
        (Some(before), Some(after)) => {
            let spent = identity::credits_as_duffs(before) - identity::credits_as_duffs(after);
            if spent <= 0 {
                (0, false)
            } else {
                (spent, true)
            }
        }
        _ => (0, false),
    }
}

/// `entry` with whether its cost is known ([`write_cost`]).
pub(in crate::real) fn costed(mut entry: journal::Entry, known: bool) -> journal::Entry {
    entry.cost_known = known;
    entry
}

/// The journal line of a Platform write evolite signed itself (BUG-145 AC-T1): what it cost from
/// the credits before and after, or no line when the write failed: nothing was signed, or the
/// network refused it.
pub(in crate::real) fn own_spend<T, E>(
    result: &Result<T, E>,
    kind: journal::Kind,
    before: Option<u64>,
    after: Option<u64>,
    acting: Option<String>,
) -> Option<journal::Entry> {
    result.as_ref().ok()?;
    Some(own_line(kind, before, after, acting))
}

/// The line of a write that went through: [`own_spend`] for a caller that returned on a refusal.
pub(in crate::real) fn own_line(
    kind: journal::Kind,
    before: Option<u64>,
    after: Option<u64>,
    acting: Option<String>,
) -> journal::Entry {
    let (spent, known) = write_cost(before, after);
    costed(journal::entry_of(kind, now(), spent, acting), known)
}

/// The first slot this computer remembers a name for (`names`, [`pending::PendingNames`])
/// whose identity exists without a DPNS name: made, its name not written.
async fn nameless_slot(
    chain: &Chain,
    wallet: &platform_wallet::PlatformWallet,
    names: &std::collections::BTreeMap<u32, String>,
) -> Option<u32> {
    for slot in names.keys() {
        if chain.nameless(wallet, *slot).await.is_some() {
            return Some(*slot);
        }
    }
    None
}

/// Why a link «where my identity is confirmed» is not taken (FEAT-0021 AC-T11), in words: nothing
/// is sent.
pub(in crate::real) fn link_refused(problem: dpns::LinkProblem) -> CoreError {
    CoreError::NotAvailable(
        match problem {
            dpns::LinkProblem::NotHttps => tr!("The link has to start with https://"),
            dpns::LinkProblem::TooLong => tr!("The link is longer than 128 characters"),
            dpns::LinkProblem::NotALink => tr!("This is not a link a browser opens"),
        }
        .into(),
    )
}

/// A failed top-up or name, in the interface's terms. A top-up that fails after its lock loses
/// nothing: the snapshot shows it as unfinished and `ResumeTopUp` finishes it.
/// BUG-243 (2): whether `watch` is the link of `label`.
pub(in crate::real) fn links(watch: &sent::Watch, label: &str) -> bool {
    matches!(watch, sent::Watch::Link { label: l } if l.eq_ignore_ascii_case(label))
}

/// BUG-243 (2): said while an earlier write of the name's link may still land.
pub(in crate::real) fn link_on_its_way() -> CoreError {
    CoreError::NotAvailable(
        tr!("The earlier change of this link may still go through: wait two minutes, then look at the name again").into(),
    )
}

/// BUG-243 (1, 4): whether `watch` is a claim or registration of `label`.
pub(in crate::real) fn claims(watch: &sent::Watch, label: &str) -> bool {
    matches!(watch, sent::Watch::Name { label: l } if l.eq_ignore_ascii_case(label))
}

/// BUG-243 (4): whether the name of the identity made in slot `index` may still land.
async fn name_may_land(
    chain: &Chain,
    wallet: &platform_wallet::PlatformWallet,
    index: u32,
    label: Option<&str>,
    unclear: &sent::Unclear,
) -> bool {
    let (Some(label), Some(made)) = (label, chain.nameless(wallet, index).await) else {
        return false;
    };
    unclear.on_their_way(&made.to_string(Encoding::Base58), |p| {
        claims(&p.watch, label)
    })
}

/// BUG-243 (4): a making or finishing of the identity in slot `index` ended with `error`. When
/// the identity is made and the error may have come after its name went out, the name is not
/// known: kept, and the slot not «unfinished» until its quiet ends.
pub(in crate::real) async fn name_not_seen(
    chain: &Chain,
    wallet: &platform_wallet::PlatformWallet,
    index: u32,
    label: Option<&str>,
    error: &str,
    unclear: &sent::Unclear,
) {
    if sent::refused_before(error) {
        return;
    }
    if let (Some(label), Some(made)) = (label, chain.nameless(wallet, index).await) {
        let made = made.to_string(Encoding::Base58);
        let _ = unclear.not_seen(sent::Pending::new(
            made.clone(),
            sent::Watch::Name {
                label: label.to_owned(),
            },
            None,
            None,
            Some(made),
        ));
    }
}

/// BUG-243 (1, 4): what a request of a name that may still land says.
fn name_may_land_text() -> &'static str {
    tr!(
        "The earlier request for this name may still go through: wait two minutes, then look at the name again"
    )
}

/// BUG-243 (1, 4): said while a claim or registration of the name may still land.
pub(in crate::real) fn name_on_its_way() -> CoreError {
    CoreError::NotAvailable(name_may_land_text().into())
}

pub(in crate::real) fn identity_failure(text: String) -> CoreError {
    if text == chain::awaiting_chain_lock_text()
        || text == chain::top_up_identity_unknown_text()
        || text == chain::top_up_settled_text()
    {
        // Not a failure of the network: what is going on and what to do, as is.
        CoreError::NotAvailable(text)
    } else {
        super::super::platform_failure(text)
    }
}

/// [`DiscoveryStep`] of a pass, `found_before` by an earlier pass of the same search. A pass
/// with slots or names missing shows what it found and goes on searching; only a complete one
/// is done. A failed pass is told only while no identity was found: beside identities the
/// search just goes on.
pub(in crate::real) fn discovery_step(
    pass: Result<chain::Discovery, String>,
    found_before: bool,
) -> DiscoveryStep {
    match pass {
        Ok(pass) => DiscoveryStep {
            status: if pass.complete {
                IdentitySearch::Done
            } else {
                IdentitySearch::Searching
            },
            found: true,
            again: !pass.complete,
        },
        Err(why) => DiscoveryStep {
            status: if found_before {
                IdentitySearch::Searching
            } else {
                IdentitySearch::Failed(why)
            },
            found: found_before,
            again: true,
        },
    }
}

pub(in crate::real) fn too_short(password: &Password) -> Result<(), CoreError> {
    if password.expose().chars().count() < MIN_PASSWORD {
        return Err(CoreError::NotAvailable(
            tr!("The new password needs at least 8 characters").into(),
        ));
    }
    Ok(())
}

fn set_search(search: &std::sync::Mutex<IdentitySearch>, state: IdentitySearch) {
    if let Ok(mut s) = search.lock() {
        *s = state;
    }
}

/// The txids of the wallet's asset locks.
async fn asset_locks(
    wallet: &platform_wallet::PlatformWallet,
) -> std::collections::HashSet<String> {
    use key_wallet::transaction_checking::transaction_router::TransactionType;
    wallet
        .state()
        .await
        .core_wallet
        .transaction_history()
        .into_iter()
        .filter(|r| r.transaction_type == TransactionType::AssetLock)
        .map(|r| r.txid.to_string())
        .collect()
}

/// Which of the wallet's identities (`slot`, id) a resumed top-up credits: the one in the lock's
/// slot, whichever is worked as. None when the wallet does not have it.
fn lock_owner<T>(mine: impl IntoIterator<Item = (Option<u32>, T)>, slot: u32) -> Option<T> {
    mine.into_iter()
        .find(|(index, _)| *index == Some(slot))
        .map(|(_, id)| id)
}

/// The lock a top-up made: the one asset lock that was not there before it. None when it cannot
/// be told (FR-3 then shows no amount, never another lock's).
fn new_lock(
    before: &std::collections::HashSet<String>,
    after: std::collections::HashSet<String>,
) -> Option<String> {
    let mut new = after.into_iter().filter(|t| !before.contains(t));
    match (new.next(), new.next()) {
        (Some(txid), None) => Some(txid),
        _ => None,
    }
}

/// Keeps what a finished top-up added, in duffs: the identity's balance after it less before it.
/// Nothing when the lock or the earlier balance is not known.
fn keep_added(journal: &journal::Journal, lock: Option<String>, before: Option<u64>, after: u64) {
    if let (Some(txid), Some(before)) = (lock, before)
        && after > before
    {
        // BUG-303: whole duffs of each balance, as [`spent_credits`].
        let added = identity::credits_as_duffs(after) - identity::credits_as_duffs(before);
        journal.keep_top_up(&txid, added);
    }
}

#[cfg(test)]
mod top_up_amount_tests {
    use super::{lock_owner, new_lock, spent_credits};

    /// BUG-303: a line is the change of the balances as the screens show them, whole duffs of
    /// each: 1 050 353 000 → 902 301 999 credits is 0.01050353 → 0.00902301 on screen, a
    /// line of 148 052 duffs (148 051 from the difference). Lines add up to the screens'.
    /// Mutant: whole duffs of the difference → red.
    #[test]
    fn a_line_is_the_change_of_the_balances_as_shown() {
        assert_eq!(
            spent_credits(Some(1_050_353_000), Some(902_301_999)),
            Some(148_052)
        );
        assert_eq!(
            spent_credits(Some(5_000), Some(5_000)),
            None,
            "nothing spent"
        );
        assert_eq!(
            spent_credits(Some(5_000), Some(6_000)),
            None,
            "credits came"
        );
        assert_eq!(spent_credits(None, Some(1)), None, "not known");
        // Many writes in a row: their lines add up to the change shown, whatever the fractions.
        let balances = [
            2_902_301_999u64,
            2_834_837_001,
            2_767_473_500,
            2_532_304_999,
        ];
        let lines: i64 = balances
            .windows(2)
            .map(|w| spent_credits(Some(w[0]), Some(w[1])).unwrap())
            .sum();
        assert_eq!(lines, 2_902_301 - 2_532_304);
    }

    fn set(ids: &[&str]) -> std::collections::HashSet<String> {
        ids.iter().map(|s| s.to_string()).collect()
    }

    /// A resumed top-up's amount is read from the identity its lock belongs to, not the one
    /// worked as: with several identities the card would show a wrong amount.
    #[test]
    fn a_resumed_top_up_belongs_to_the_identity_of_its_slot() {
        let mine = [(Some(0), "shown"), (Some(3), "owner"), (None, "no slot")];
        assert_eq!(lock_owner(mine, 3), Some("owner"));
        assert_eq!(lock_owner(mine, 0), Some("shown"));
        assert_eq!(lock_owner(mine, 7), None, "not one of this wallet's");
    }

    /// FR-3: only a lock that can be told for certain gets the amount.
    #[test]
    fn the_new_lock_is_the_only_one_that_was_not_there() {
        assert_eq!(
            new_lock(&set(&["a"]), set(&["a", "b"])).as_deref(),
            Some("b")
        );
        assert_eq!(new_lock(&set(&["a"]), set(&["a"])), None, "none new");
        assert_eq!(new_lock(&set(&[]), set(&["a", "b"])), None, "two new");
    }
}

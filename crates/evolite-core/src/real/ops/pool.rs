//! The private pool: connecting it, moving DASH in and out, paying from it.

use crate::real::*;

impl Real {
    /// Connects the open wallet's shielded pool once per run, in the background. The
    /// first time needs the seed (the viewing keys are saved then), so only an unlocked
    /// wallet; a failure is tried again a minute later.
    pub(in crate::real) fn connect_pool(&self) {
        if !cfg!(feature = "pool") {
            return;
        }
        let Some((id, Some(seed))) = self.unlocked.as_ref().map(|o| (o.id, o.seed.clone())) else {
            return;
        };
        {
            let mut connected = self.pool_wallet.lock().unwrap_or_else(|e| e.into_inner());
            if *connected == Some(id) {
                return;
            }
            *connected = Some(id);
        }
        let chain = self.chain.clone();
        let slot = self.pool_wallet.clone();
        let contacts = self.private_sync.clone();
        let db = self.paths.pool.clone();
        let dirty = self.dirty.clone();
        let wake = self.wake.clone();
        let working = self.work(PlatformWork::Pool);
        let task = tokio::spawn(async move {
            let result = match chain.wallet(&id).await {
                Some(wallet) => {
                    chain
                        .connect_pool(&wallet, super::super::seed_bytes(&seed), &db)
                        .await
                }
                None => Err(tr!("the wallet is not loaded").to_owned()),
            };
            drop(seed);
            drop(working);
            match result {
                Ok(()) => {
                    contacts.connected(id);
                    dirty.store(true, Ordering::Relaxed);
                    wake();
                }
                Err(_) => {
                    crate::diag::platform_failed("pool_connect", "failed");
                    tokio::time::sleep(POOL_RETRY).await;
                    let mut connected = slot.lock().unwrap_or_else(|e| e.into_inner());
                    if *connected == Some(id) {
                        *connected = None;
                    }
                }
            }
        });
        // The seed goes with the lock, not when the connection ends.
        self.keyed_tasks
            .add(super::keyed::POOL, task.abort_handle());
    }

    /// What every pool move needs: the open wallet with its keys and seed, proofs, a connected
    /// pool, and no other move under way (it is marked under way here).
    pub(in crate::real) fn pool_move(
        &self,
    ) -> Result<(WalletId, key_wallet::Wallet, Arc<super::super::Seed>), CoreError> {
        let open = self
            .unlocked
            .as_ref()
            .ok_or(CoreError::NotAvailable(tr!("The wallet is locked").into()))?;
        let (Some(keys), Some(seed)) = (open.keys.clone(), open.seed.clone()) else {
            return Err(CoreError::NotAvailable(tr!("The keys are not open").into()));
        };
        if !cfg!(feature = "pool") {
            return Err(CoreError::NotAvailable(
                tr!("This build of evolite has no private pool").into(),
            ));
        }
        if !self.chain.platform_ready() {
            return Err(CoreError::NotSynced);
        }
        let connected = *self.pool_wallet.lock().unwrap_or_else(|e| e.into_inner());
        if connected != Some(open.id) {
            return Err(CoreError::NotAvailable(
                tr!("The private pool is still connecting — try again in a minute").into(),
            ));
        }
        self.claim_pool_operation()?;
        Ok((open.id, keys, seed))
    }

    pub(super) fn claim_pool_operation(&self) -> Result<(), CoreError> {
        if self.pool_busy.swap(true, Ordering::AcqRel) {
            return Err(CoreError::NotAvailable(
                tr!("A pool operation is already running — wait for it").into(),
            ));
        }
        Ok(())
    }

    /// Runs a pool move off the loop: `Progress { what }` about every second while the proof
    /// is built (an estimate: the prover says nothing), then what `answer` makes of the result.
    pub(in crate::real) fn pool_job<T: Send + 'static>(
        &self,
        what: &'static str,
        job: impl Future<Output = Result<T, CoreError>> + Send + 'static,
        answer: impl FnOnce(Result<T, CoreError>) -> Event + Send + 'static,
    ) {
        let busy = self.pool_busy.clone();
        let out = self.out.clone();
        let wake = self.wake.clone();
        let ticking = busy.clone();
        tokio::spawn(async move {
            let started = tokio::time::Instant::now();
            while ticking.load(Ordering::Relaxed) {
                let fraction = (started.elapsed().as_secs_f32() / POOL_PROOF_SECS).min(0.95);
                let _ = out.send(Event::Progress { what, fraction });
                wake();
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        });
        let dirty = self.dirty.clone();
        self.answer_later("task:pool_job", async move {
            let result = job.await;
            busy.store(false, Ordering::Relaxed);
            dirty.store(true, Ordering::Relaxed);
            answer(result)
        });
    }

    /// "Hide": credits of the identity the interface shows, the wallet's Platform
    /// addresses, or Core funds (an asset lock) into the pool, to the wallet's own private
    /// address.
    pub(in crate::real) fn shield(
        &self,
        from: ShieldSource,
        amount: Duffs,
    ) -> Result<(), CoreError> {
        let credits = positive_credits(amount)?;
        // Core coins are known only after the filters have been checked up to the tip.
        if from == ShieldSource::Core {
            let status = self.chain.status();
            if !coins_known(&status, true) || status.phase == Phase::Error {
                return Err(CoreError::NotSynced);
            }
        }
        let (id, keys, _) = self.pool_move()?;
        let chain = self.chain.clone();
        let journal = self.journal.clone();
        // The identity the screen shows when the command comes: the task checks, pays
        // and signs as it even if the choice moves while it runs, and refuses if it is gone.
        let pinned = self.shown_now(id);
        self.pool_job(
            "shield",
            async move {
                let wallet = loaded(&chain, &id).await?;
                // From the credits: the identity shown at the start, for all of it.
                let me = match from {
                    ShieldSource::Credits => Some(pinned_acting(&wallet, pinned).await.ok_or(
                        CoreError::NotAvailable(tr!("The wallet has no identity").into()),
                    )?),
                    _ => None,
                };
                // Credits and Platform addresses leave a line in the history (Core has its own,
                // the asset lock); what left them is read before and after.
                let (label, before) = match (from, &me) {
                    // The labels the layers read the source from.
                    (ShieldSource::Credits, Some((_, me))) => (
                        crate::layers::FROM_CREDITS,
                        chain.identity_credits(&wallet, me, false).await,
                    ),
                    (ShieldSource::Credits, None) => unreachable!("read above"),
                    (ShieldSource::PlatformAddress, _) => (
                        crate::layers::FROM_PLATFORM_ADDRESS,
                        chain.platform_address(&wallet).await.ok().map(|(_, c)| c),
                    ),
                    (ShieldSource::Core, _) => (crate::layers::FROM_CORE, None),
                };
                match (from, &me) {
                    (ShieldSource::Credits, Some((_, me))) => {
                        chain
                            .shield_from_identity(&wallet, &keys, me, credits)
                            .await
                    }
                    (ShieldSource::Credits, None) => unreachable!("read above"),
                    (ShieldSource::PlatformAddress, _) => {
                        chain
                            .shield_from_platform_address(&wallet, &keys, credits)
                            .await
                    }
                    // Duffs locked on Core; an unfinished lock is finished instead — only when
                    // that is what was asked.
                    (ShieldSource::Core, _) => {
                        let duffs = credits / 1000;
                        let pending = chain.unfinished_pool_input(&wallet).await;
                        match checked_shield_input(pending, duffs)? {
                            Some(point) => chain.shield_from_lock(&wallet, &keys, point).await,
                            None => chain.shield_from_core(&wallet, &keys, duffs).await,
                        }
                    }
                }
                .map_err(pool_error)?;
                if from != ShieldSource::Core {
                    let after = match &me {
                        Some((_, me)) => chain.identity_credits(&wallet, me, true).await,
                        None => chain.platform_address(&wallet).await.ok().map(|(_, c)| c),
                    };
                    let moved = amount;
                    let acting = me.map(|(acting, _)| acting);
                    journal.add(journal::Entry {
                        at: now(),
                        what: journal::What::Shield {
                            from: label.to_owned(),
                        },
                        // Platform addresses are read again only by their sync: until then the
                        // fee is not known, and the line shows the amount alone.
                        spent: spent_credits(before, after)
                            .filter(|s| *s > moved)
                            .unwrap_or(moved),
                        moved,
                        identity: acting,
                        ..Default::default()
                    });
                }
                Ok(())
            },
            |result| Event::Done {
                what: DoneWhat::Shield,
                result,
                ask: None,
            },
        );
        Ok(())
    }

    /// "Unshield": out of the pool to the wallet's own Platform address.
    pub(in crate::real) fn unshield(&self, amount: Duffs) -> Result<(), CoreError> {
        let credits = positive_credits(amount)?;
        let (id, _, seed) = self.pool_move()?;
        let chain = self.chain.clone();
        self.pool_job(
            "unshield",
            async move {
                let wallet = loaded(&chain, &id).await?;
                let (to, _) = chain
                    .platform_address(&wallet)
                    .await
                    .map_err(CoreError::Failed)?;
                chain
                    .unshield(&wallet, super::super::seed_bytes(&seed), &to, credits)
                    .await
                    .map_err(pool_error)
            },
            |result| Event::Done {
                what: DoneWhat::Unshield,
                result,
                ask: None,
            },
        );
        Ok(())
    }

    /// «Unshield» to the wallet's own Core balance — out of the pool to the next
    /// unused address of the BIP44 change chain (not the one «Receive» shows), which Platform pays
    /// out in a few minutes. Shown at once as «From the pool to your Core balance», being sent;
    /// the pool's line, matched by that address, takes its place.
    pub(in crate::real) fn unshield_to_core(&self, amount: Duffs) -> Result<(), CoreError> {
        let credits = positive_credits(amount)?;
        let (id, _, seed) = self.pool_move()?;
        let chain = self.chain.clone();
        let sending = self.platform_sending.clone();
        let key = sending.lock().unwrap_or_else(|e| e.into_inner()).start(
            ActivityKind::PoolToCore { arrived: false },
            amount,
            now(),
        );
        let pending = sending.clone();
        self.pool_job(
            "unshield",
            async move {
                let wallet = loaded(&chain, &id).await?;
                // Reserved until the payout: no other withdrawal and no Core payment's
                // change takes it meanwhile.
                let to = chain
                    .own_change_address(&wallet)
                    .await
                    .map_err(CoreError::Failed)?;
                pending
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .set_payout(key, &to);
                let sent = chain
                    .pool_withdraw(&wallet, super::super::seed_bytes(&seed), &to, credits)
                    .await;
                // Refused: the address is free again. Maybe gone: kept, its line holds it.
                if matches!(sent, Err(pool::PoolError::Failed(_))) {
                    chain.release_change_address(&wallet, &to).await;
                }
                pool_delivery(sent)
            },
            move |result| {
                unshield_answer(
                    &mut sending.lock().unwrap_or_else(|e| e.into_inner()),
                    key,
                    result,
                    now(),
                )
            },
        );
        Ok(())
    }

    /// "Unshield" into the identity's credits: out of the pool into the identity the interface
    /// shows, which gets `amount`; Platform's fee comes from the notes on top.
    pub(in crate::real) fn top_up_from_pool(&self, amount: Duffs) -> Result<(), CoreError> {
        let credits = positive_credits(amount)?;
        let (id, _, seed) = self.pool_move()?;
        let chain = self.chain.clone();
        // The identity the screen shows when the command comes: the task checks, pays
        // and signs as it even if the choice moves while it runs, and refuses if it is gone.
        let pinned = self.shown_now(id);
        self.pool_job(
            "pool-top-up",
            async move {
                let wallet = loaded(&chain, &id).await?;
                // The recipient is the identity shown at the command.
                let (_, me) =
                    pinned_acting(&wallet, pinned)
                        .await
                        .ok_or(CoreError::NotAvailable(
                            tr!("The wallet has no identity").into(),
                        ))?;
                chain
                    .top_up_from_pool(&wallet, super::super::seed_bytes(&seed), &me, credits)
                    .await
                    .map_err(pool_error)
            },
            |result| Event::Done {
                what: DoneWhat::PoolTopUp,
                result,
                ask: None,
            },
        );
        Ok(())
    }

    /// "Send" from the pool: to a private address it stays private; to a Platform address
    /// it leaves the pool (and is seen); to a Core address it is withdrawn, paid out by Platform
    /// minutes later. Answered with `Sent`.
    pub(in crate::real) fn send_from_pool(
        &self,
        payment: u64,
        to: &str,
        amount: Duffs,
        kept: Kept,
    ) -> Result<(), CoreError> {
        enum To {
            Private,
            Platform,
            Core,
        }
        let credits = positive_credits(amount)?;
        let to = to.trim().to_owned();
        // Only this network's addresses: the same keys on the other one are another wallet.
        let kind = if to.to_ascii_lowercase().starts_with(platform_hrp()) {
            if pool::is_private_address(&to) {
                To::Private
            } else if PlatformAddress::from_bech32m_string(&to).is_ok() {
                To::Platform
            } else {
                return Err(CoreError::BadAddress);
            }
        } else {
            payee(&to)?
                .require_network(crate::network::dash())
                .map_err(|_| CoreError::BadAddress)?;
            To::Core
        };
        let (id, _, seed) = self.pool_move()?;
        let chain = self.chain.clone();
        // In the history from now on, as "being sent", until the pool's store has its line:
        // the proof takes tens of seconds before Platform is even asked.
        let sending = self.platform_sending.clone();
        let key = sending.lock().unwrap_or_else(|e| e.into_inner()).start(
            ActivityKind::PoolSent,
            amount,
            now(),
        );
        let notes = self.notes.clone();
        let signed = now();
        self.pool_job(
            "send",
            async move {
                let wallet = loaded(&chain, &id).await?;
                let sent = match kind {
                    To::Private => {
                        chain
                            .pool_transfer(&wallet, super::super::seed_bytes(&seed), &to, credits)
                            .await
                    }
                    To::Platform => {
                        chain
                            .unshield(&wallet, super::super::seed_bytes(&seed), &to, credits)
                            .await
                    }
                    To::Core => {
                        chain
                            .pool_withdraw(&wallet, super::super::seed_bytes(&seed), &to, credits)
                            .await
                    }
                };
                let sent = pool_delivery(sent);
                // Its line (and so its key) comes with the pool's store: the note waits for it,
                // encrypted, after a restart too.
                if sent.is_ok() && !kept.is_empty() {
                    keep_note(notes, move |n| {
                        n.set_pending(
                            notes::Pending::Pool,
                            (amount, signed),
                            kept.note,
                            kept.rate.as_ref(),
                        )
                    })
                    .await;
                }
                sent
            },
            move |result| {
                // "No answer" may still be taken: shown until the pool has it, or a while.
                sending.lock().unwrap_or_else(|e| e.into_inner()).answered(
                    key,
                    result.is_ok(),
                    now(),
                );
                Event::Sent {
                    id: payment,
                    result: result.map(|relayed| SentPayment {
                        txid: String::new(),
                        amount,
                        fee: 0,
                        relayed,
                    }),
                }
            },
        );
        Ok(())
    }
}

/// Keep the in-memory line for up to five minutes after an uncertain answer.
/// Only a matching payout can replace it earlier. This is not a durable receipt.
fn unshield_answer(
    sending: &mut platform_sending::PlatformSending,
    key: u64,
    result: Result<bool, CoreError>,
    at: Timestamp,
) -> Event {
    sending.answered(key, result.is_ok(), at);
    let result = result.and_then(|confirmed| {
        if confirmed {
            Ok(())
        } else {
            Err(pool_error(pool::PoolError::Unconfirmed))
        }
    });
    Event::Done {
        what: DoneWhat::Unshield,
        result,
        ask: None,
    }
}

/// Keep possibly accepted writes in the pending history, even without confirmation.
fn pool_delivery(result: Result<(), pool::PoolError>) -> Result<bool, CoreError> {
    match result {
        Ok(()) => Ok(true),
        Err(pool::PoolError::Unconfirmed) => Ok(false),
        Err(error) => Err(pool_error(error)),
    }
}

fn checked_shield_input<T>(pending: Option<(T, u64)>, duffs: u64) -> Result<Option<T>, CoreError> {
    stopped_shield_first(pending.as_ref().map(|(_, amount)| *amount), duffs)?;
    Ok(pending.map(|(point, _)| point))
}

/// A pool move that failed, for the screens; one that may have gone says so and is not retried.
/// A shield from Core with a stopped one's lock still there (`locked`, duffs)
/// finishes that lock — so only when the amount asked is that lock's, as «Continue» asks.
/// Another amount is refused: the person would see one amount and the other lock would go,
/// past the threshold's tick for its size.
pub(in crate::real) fn stopped_shield_first(
    locked: Option<u64>,
    duffs: u64,
) -> Result<(), CoreError> {
    match locked {
        Some(locked) if locked != duffs => Err(CoreError::NotAvailable(
            tr!("First finish the stopped transfer to the pool — its money is already locked")
                .into(),
        )),
        _ => Ok(()),
    }
}

pub(in crate::real) fn pool_error(error: pool::PoolError) -> CoreError {
    match error {
        pool::PoolError::Unconfirmed => CoreError::Failed(
            tr!("Handed to the network, but not confirmed yet — do not repeat it: the next pool check shows the outcome").into(),
        ),
        // A key's refusal, a lack of credits — as for every write.
        pool::PoolError::Failed(text) => super::super::platform_failure(text),
    }
}

/// A positive amount in credits (1 duff = 1000 credits): a pool move, a credit transfer.
pub(in crate::real) fn positive_credits(amount: Duffs) -> Result<u64, CoreError> {
    positive_duffs(amount)?
        .checked_mul(1000)
        .ok_or(CoreError::BadAmount)
}

#[cfg(test)]
mod shield_tests {
    use super::*;

    #[test]
    fn unconfirmed_pool_withdrawals_keep_the_pending_line() {
        assert_eq!(pool_delivery(Err(pool::PoolError::Unconfirmed)), Ok(false));
        assert_eq!(pool_delivery(Ok(())), Ok(true));
        assert!(pool_delivery(Err(pool::PoolError::Failed("refused".into()))).is_err());
    }

    #[test]
    fn unshield_answer_waits_for_the_matching_payout_or_timeout() {
        let start = || {
            let mut sending = platform_sending::PlatformSending::default();
            let key = sending.start(ActivityKind::PoolToCore { arrived: false }, 10_000, 100);
            sending.set_payout(key, "ours");
            let result = pool_delivery(Err(pool::PoolError::Unconfirmed));
            let event = unshield_answer(&mut sending, key, result, 120);
            assert!(matches!(
                event,
                Event::Done {
                    what: DoneWhat::Unshield,
                    result: Err(_),
                    ..
                }
            ));
            sending
        };
        let mut sending = start();
        let mut line = sending
            .apply(vec![], 121)
            .pop()
            .expect("pending after the answer");
        assert_eq!(line.proof, Proof::Sending);
        assert_eq!(line.amount, -10_000);
        line.kind = ActivityKind::PoolSent;
        line.at = 122;
        line.id = 1;
        line.fee = Some(500);
        line.amount = -10_500;
        line.proof = Proof::Proved;
        line.address = Some("other".into());
        assert_eq!(sending.apply(vec![line.clone()], 123).len(), 2);
        line.address = Some("ours".into());
        line.amount = -11_500;
        assert_eq!(sending.apply(vec![line.clone()], 124).len(), 2);
        line.amount = -10_500;
        line.kind = ActivityKind::PoolToCore { arrived: false };
        assert_eq!(sending.apply(vec![line], 125).len(), 1);
        assert!(sending.apply(vec![], 126).is_empty());
        let mut waiting = start();
        assert_eq!(waiting.apply(vec![], 419).len(), 1);
        assert!(waiting.apply(vec![], 420).is_empty());
        let mut refused = platform_sending::PlatformSending::default();
        let key = refused.start(ActivityKind::PoolToCore { arrived: false }, 10_000, 100);
        let _ = unshield_answer(&mut refused, key, Err(CoreError::BadAmount), 120);
        assert!(refused.apply(vec![], 121).is_empty());
    }

    #[test]
    fn shield_continuation_keeps_the_checked_input() {
        assert_eq!(checked_shield_input(Some((7, 42)), 42), Ok(Some(7)));
        assert!(checked_shield_input(Some((7, 42)), 41).is_err());
        assert_eq!(checked_shield_input::<u8>(None, 42), Ok(None));
    }

    /// A shield from Core waits for the sync to know the coins — before the
    /// wallet, the keys or the pool are even looked at.
    #[tokio::test]
    async fn a_shield_from_core_waits_for_the_sync() {
        let dir = std::env::temp_dir().join(format!("evolite-test-shield-{}", std::process::id()));
        let (out, _answers) = std::sync::mpsc::channel();
        let core = Real::new(dir.clone(), "0000beef".into(), out, Arc::new(|| {}));
        assert_eq!(
            core.shield(ShieldSource::Core, 100_000),
            Err(CoreError::NotSynced)
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    /// With a stopped shield's lock there, only its own amount goes on (that
    /// lock, as «Continue» asks); another amount is refused with what to do first, and with no
    /// stopped one any amount goes.
    #[test]
    fn a_stopped_shield_is_finished_only_for_its_own_amount() {
        assert_eq!(stopped_shield_first(Some(100_000_000), 100_000_000), Ok(()));
        match stopped_shield_first(Some(100_000_000), 10_000_000) {
            Err(CoreError::NotAvailable(why)) => {
                assert!(
                    why.contains("First finish the stopped transfer to the pool"),
                    "{why}"
                )
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(stopped_shield_first(None, 10_000_000), Ok(()));
    }
}

#[cfg(all(test, feature = "pool"))]
mod offline_pool_tests {
    #![allow(clippy::expect_used, clippy::unwrap_used, reason = "tests")]
    use super::*;

    const PHRASE: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
    const CORE_ADDRESS: &str = "yMrDQWqicXKL8xdJg23oYVVqKNtm5AwvXQ";

    fn temp_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("evolite-pool-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn unlocked(
        keys: Option<key_wallet::Wallet>,
        seed: Option<Arc<evolite_memlock::Locked<64>>>,
    ) -> Unlocked {
        Unlocked {
            id: [0u8; 32],
            meta: VaultMeta {
                network: network().into(),
                wallet_id: "ab".repeat(32),
                birth_height: 0,
                word_count: 12,
                created_at: 0,
            },
            keys,
            seed,
            passphrase: false,
        }
    }

    fn core_with_events(name: &str) -> (Real, Receiver<Event>) {
        let dir = temp_dir(name);
        let (out, rx) = std::sync::mpsc::channel();
        let core = Real::new(dir, "0000beef".into(), out, Arc::new(|| {}));
        (core, rx)
    }

    /// A core whose wallet is open in a store and whose chain reports running, still offline
    /// (no SPV client and no connected pool).
    async fn running_core(name: &str) -> (Real, Receiver<Event>) {
        let dir = temp_dir(name);
        let paths = Paths::new(dir.clone(), "0000beef");
        let meta = VaultMeta {
            network: network().into(),
            wallet_id: "ab".repeat(32),
            birth_height: 1_000,
            word_count: 12,
            created_at: 1_793_000_000,
        };
        let cheap = KdfParams {
            memory_kib: 256,
            iterations: 1,
            parallelism: 1,
        };
        let file = vault::seal(&vault::Secret::new(PHRASE, ""), "pw", meta, cheap).unwrap();
        vault::save(&paths.vault, &file).unwrap();
        let (out, rx) = std::sync::mpsc::channel();
        let mut core = Real::new(dir, "0000beef".into(), out, Arc::new(|| {}));
        assert_eq!(core.unlock(&Password::new("pw".into())).await, Ok(()));
        core.chain
            .open_store_only(&core.paths.chain)
            .await
            .expect("the store opens");
        assert_eq!(core.attach_wallet().await, Ok(()));
        core.chain.mark_running_for_test();
        (core, rx)
    }

    fn lists_in(chain: &Chain) {
        chain.set_status(|s| {
            s.masternodes = Some(sync::Stage {
                height: 1,
                target: 1,
                done: true,
            });
        });
    }

    fn coins_known_and_lists_in(core: &Real) {
        core.chain.set_status(|s| {
            s.phase = sync::Phase::Synced;
            s.headers = Some(sync::Stage {
                height: 1,
                target: 1,
                done: true,
            });
            s.masternodes = Some(sync::Stage {
                height: 1,
                target: 1,
                done: true,
            });
            s.wallet_synced = Some(1);
            s.wallet_at_tip = Some(1);
        });
    }

    fn mark_pool_connected(core: &Real) {
        let id = core.unlocked.as_ref().unwrap().id;
        *core.pool_wallet.lock().unwrap() = Some(id);
    }

    fn not_available<T>(result: Result<T, CoreError>, needle: &str) {
        match result {
            Err(CoreError::NotAvailable(text)) => assert!(text.contains(needle), "{text}"),
            Err(other) => panic!("{other:?}"),
            Ok(_) => panic!("unexpected success"),
        }
    }

    fn failed<T>(result: Result<T, CoreError>, needle: &str) {
        match result {
            Err(CoreError::Failed(text)) => assert!(text.contains(needle), "{text}"),
            Err(other) => panic!("{other:?}"),
            Ok(_) => panic!("unexpected success"),
        }
    }

    fn platform_address() -> String {
        PlatformAddress::P2pkh([7; 20]).to_bech32m_string(crate::network::dash())
    }

    fn private_address() -> String {
        (0u8..=255)
            .find_map(|seed| {
                let raw = std::array::from_fn(|i| seed.wrapping_add(i as u8).wrapping_mul(31));
                dpp::address_funds::OrchardAddress::from_raw_bytes(&raw).ok()
            })
            .expect("an Orchard address")
            .to_bech32m_string(crate::network::dash())
    }

    async fn next_event(rx: &Receiver<Event>) -> Event {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            match rx.try_recv() {
                Ok(event) => return event,
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    assert!(
                        tokio::time::Instant::now() < deadline,
                        "no event from the background job"
                    );
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                Err(e) => panic!("the events channel ended: {e:?}"),
            }
        }
    }

    async fn done_event(rx: &Receiver<Event>) -> (DoneWhat, Result<(), CoreError>) {
        loop {
            match next_event(rx).await {
                Event::Progress { what, fraction } => {
                    assert!((0.0..=1.0).contains(&fraction), "{what}: {fraction}");
                }
                Event::Done { what, result, ask } => {
                    assert_eq!(ask, None);
                    return (what, result);
                }
                other => panic!("unexpected event: {other:?}"),
            }
        }
    }

    async fn sent_event(rx: &Receiver<Event>) -> (u64, Result<SentPayment, CoreError>) {
        loop {
            match next_event(rx).await {
                Event::Progress { .. } => {}
                Event::Sent { id, result } => return (id, result),
                other => panic!("unexpected event: {other:?}"),
            }
        }
    }

    #[test]
    fn pool_amounts_must_be_positive_credits() {
        assert_eq!(positive_credits(0), Err(CoreError::BadAmount));
        assert_eq!(positive_credits(-5), Err(CoreError::BadAmount));
        assert_eq!(positive_credits(7), Ok(7_000));
        assert_eq!(positive_credits(i64::MAX), Err(CoreError::BadAmount));
        assert_eq!(positive_duffs(0), Err(CoreError::BadAmount));
        assert_eq!(positive_duffs(5), Ok(5));
    }

    #[test]
    fn a_pool_error_keeps_unconfirmed_and_maps_the_rest() {
        match pool_error(pool::PoolError::Unconfirmed) {
            CoreError::Failed(text) => assert!(text.contains("do not repeat it"), "{text}"),
            other => panic!("{other:?}"),
        }
        assert_eq!(
            pool_error(pool::PoolError::Failed("insufficient funds".into())),
            CoreError::NotEnough
        );
        assert_eq!(
            pool_error(pool::PoolError::Failed(
                tr!("The wallet has no identity").to_owned()
            )),
            CoreError::NotAvailable(tr!("Make an identity first").into())
        );
        assert_eq!(
            pool_error(pool::PoolError::Failed("boom".into())),
            CoreError::Failed("boom".into())
        );
    }

    #[tokio::test]
    async fn a_pool_move_checks_the_wallet_sync_connection_and_busy_state() {
        let (mut core, _rx) = core_with_events("move-checks");
        not_available(core.pool_move(), "The wallet is locked");
        core.unlocked = Some(unlocked(None, None));
        not_available(core.pool_move(), "The keys are not open");
        let keys = keys_of(PHRASE).unwrap();
        let seed = seed_of(&vault::Secret::new(PHRASE, "")).unwrap();
        core.unlocked = Some(unlocked(Some(keys), Some(seed.clone())));
        assert!(matches!(core.pool_move(), Err(CoreError::NotSynced)));
        lists_in(&core.chain);
        not_available(core.pool_move(), "still connecting");
        *core.pool_wallet.lock().unwrap() = Some([0u8; 32]);
        core.pool_busy.store(true, Ordering::Relaxed);
        not_available(core.pool_move(), "already running");
        assert!(core.pool_busy.load(Ordering::Relaxed));
        core.pool_busy.store(false, Ordering::Relaxed);
        let (id, _, returned) = core.pool_move().expect("every condition holds");
        assert_eq!(id, [0u8; 32]);
        assert!(Arc::ptr_eq(&seed, &returned));
        assert!(core.pool_busy.load(Ordering::Relaxed));
    }

    #[tokio::test]
    async fn connecting_the_pool_skips_locked_and_keyless_wallets() {
        let (mut core, _rx) = core_with_events("connect-skip");
        core.connect_pool();
        assert!(core.pool_wallet.lock().unwrap().is_none());
        core.unlocked = Some(unlocked(None, None));
        core.connect_pool();
        assert!(core.pool_wallet.lock().unwrap().is_none());
        let keys = keys_of(PHRASE).unwrap();
        core.unlocked = Some(unlocked(Some(keys), None));
        core.connect_pool();
        assert!(core.pool_wallet.lock().unwrap().is_none());
        assert!(core.keyed_tasks.clone().cut().is_empty(), "no task started");
        let seed = seed_of(&vault::Secret::new(PHRASE, "")).unwrap();
        core.unlocked = Some(unlocked(None, Some(seed)));
        *core.pool_wallet.lock().unwrap() = Some([0u8; 32]);
        core.connect_pool();
        tokio::task::yield_now().await;
        assert!(
            core.keyed_tasks.clone().cut().is_empty(),
            "an already connected wallet starts no second task"
        );
        assert_eq!(*core.pool_wallet.lock().unwrap(), Some([0u8; 32]));
    }

    #[tokio::test(start_paused = true)]
    async fn a_failed_pool_connection_is_forgotten_for_a_retry() {
        let (mut core, _rx) = core_with_events("connect-retry");
        core.dirty.store(false, Ordering::Relaxed);
        let seed = seed_of(&vault::Secret::new(PHRASE, "")).unwrap();
        core.unlocked = Some(unlocked(None, Some(seed)));
        core.connect_pool();
        assert_eq!(*core.pool_wallet.lock().unwrap(), Some([0u8; 32]));
        for _ in 0..20 {
            tokio::task::yield_now().await;
            if core.pool_wallet.lock().unwrap().is_none() {
                break;
            }
            tokio::time::advance(Duration::from_secs(61)).await;
        }
        assert!(
            core.pool_wallet.lock().unwrap().is_none(),
            "a failed connection is cleared after its retry wait"
        );
        assert!(
            core.works.now().is_empty(),
            "the failed connection's work guard is gone"
        );
    }

    #[tokio::test]
    async fn a_pool_job_reports_progress_and_clears_the_busy_mark() {
        let (core, rx) = core_with_events("job");
        core.dirty.store(false, Ordering::Relaxed);
        core.pool_busy.store(true, Ordering::Relaxed);
        let (release, wait) = tokio::sync::oneshot::channel::<()>();
        core.pool_job(
            "test",
            async move {
                let _ = wait.await;
                Ok::<u8, CoreError>(5)
            },
            |result| Event::Done {
                what: DoneWhat::Shield,
                result: result.map(|_| ()),
                ask: None,
            },
        );
        match next_event(&rx).await {
            Event::Progress { what, fraction } => {
                assert_eq!(what, "test");
                assert!((0.0..=1.0).contains(&fraction));
            }
            other => panic!("expected progress first: {other:?}"),
        }
        release.send(()).unwrap();
        let (what, result) = done_event(&rx).await;
        assert!(matches!(what, DoneWhat::Shield));
        assert_eq!(result, Ok(()));
        assert!(!core.pool_busy.load(Ordering::Relaxed));
        assert!(core.dirty.load(Ordering::Relaxed));
    }

    #[tokio::test]
    async fn a_shield_checks_its_source_before_the_pool() {
        let (core, _rx) = core_with_events("shield-source");
        assert_eq!(
            core.shield(ShieldSource::Core, 0),
            Err(CoreError::BadAmount)
        );
        not_available(core.shield(ShieldSource::Credits, 100_000), "locked");
        assert_eq!(
            core.shield(ShieldSource::Core, 100_000),
            Err(CoreError::NotSynced)
        );
        coins_known_and_lists_in(&core);
        core.chain.set_status(|s| s.phase = sync::Phase::Error);
        assert_eq!(
            core.shield(ShieldSource::Core, 100_000),
            Err(CoreError::NotSynced)
        );
        coins_known_and_lists_in(&core);
        not_available(core.shield(ShieldSource::Core, 100_000), "locked");
        not_available(
            core.shield(ShieldSource::PlatformAddress, 100_000),
            "locked",
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_shield_from_credits_without_an_identity_is_refused() {
        let (mut core, rx) = running_core("shield-credits").await;
        coins_known_and_lists_in(&core);
        mark_pool_connected(&core);
        assert_eq!(core.shield(ShieldSource::Credits, 100_000), Ok(()));
        let (what, result) = done_event(&rx).await;
        assert!(matches!(what, DoneWhat::Shield));
        not_available(result, "The wallet has no identity");
        assert!(!core.pool_busy.load(Ordering::Relaxed));
        let id = core.unlocked.as_ref().unwrap().id;
        core.shown_now = Some((id, Identifier::from([7; 32])));
        assert_eq!(core.shield(ShieldSource::Credits, 100_000), Ok(()));
        let (what, result) = done_event(&rx).await;
        assert!(matches!(what, DoneWhat::Shield));
        not_available(result, "The wallet has no identity");
        let dir = core.paths.root.clone();
        core.chain.stop().await;
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn pool_moves_reach_the_wallet_then_report_the_disconnected_pool() {
        let (core, rx) = running_core("moves").await;
        coins_known_and_lists_in(&core);
        mark_pool_connected(&core);
        let id = core.unlocked.as_ref().unwrap().id;

        assert_eq!(core.shield(ShieldSource::PlatformAddress, 100_000), Ok(()));
        let (what, result) = done_event(&rx).await;
        assert!(matches!(what, DoneWhat::Shield));
        failed(result, "The private pool is not connected yet");

        assert_eq!(core.shield(ShieldSource::Core, 100_000), Ok(()));
        let (what, result) = done_event(&rx).await;
        assert!(matches!(what, DoneWhat::Shield));
        failed(result, "The private pool is not connected yet");

        assert_eq!(core.unshield(100_000), Ok(()));
        let (what, result) = done_event(&rx).await;
        assert!(matches!(what, DoneWhat::Unshield));
        failed(result, "The private pool is not connected yet");

        assert_eq!(core.top_up_from_pool(100_000), Ok(()));
        let (what, result) = done_event(&rx).await;
        assert!(matches!(what, DoneWhat::PoolTopUp));
        not_available(result, "The wallet has no identity");

        let wallet = core.chain.wallet(&id).await.expect("the wallet is open");
        let expected = core
            .chain
            .own_change_address(&wallet)
            .await
            .expect("a change address");
        core.chain.release_change_address(&wallet, &expected).await;
        assert_eq!(core.unshield_to_core(100_000), Ok(()));
        let (what, result) = done_event(&rx).await;
        assert!(matches!(what, DoneWhat::Unshield));
        failed(result, "The private pool is not connected yet");
        let after = core
            .chain
            .own_change_address(&wallet)
            .await
            .expect("a change address");
        assert_eq!(
            after, expected,
            "a refused withdrawal frees its change address"
        );
        core.chain.release_change_address(&wallet, &after).await;
        assert!(
            core.platform_sending
                .lock()
                .unwrap()
                .apply(Vec::new(), 0)
                .is_empty()
        );
        assert!(!core.pool_busy.load(Ordering::Relaxed));

        let dir = core.paths.root.clone();
        core.chain.stop().await;
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn sending_from_the_pool_checks_the_payee_before_locking_the_pool() {
        let (core, _rx) = core_with_events("send-payee");
        let bad_platform = format!("{}1broken", platform_hrp());
        let other_network =
            PlatformAddress::P2pkh([7; 20]).to_bech32m_string(key_wallet::Network::Mainnet);
        let platform = platform_address();
        let private = private_address();
        assert_eq!(
            core.send_from_pool(1, &bad_platform, 0, Kept::default()),
            Err(CoreError::BadAmount)
        );
        assert_eq!(
            core.send_from_pool(1, &bad_platform, 1_000, Kept::default()),
            Err(CoreError::BadAddress)
        );
        assert_eq!(
            core.send_from_pool(1, "not-an-address", 1_000, Kept::default()),
            Err(CoreError::BadAddress)
        );
        assert_eq!(
            core.send_from_pool(1, &other_network, 1_000, Kept::default()),
            Err(CoreError::BadAddress)
        );
        for to in [platform.as_str(), private.as_str(), CORE_ADDRESS] {
            not_available(core.send_from_pool(1, to, 1_000, Kept::default()), "locked");
        }
        drop(core);

        let (core, rx) = running_core("send-pool").await;
        coins_known_and_lists_in(&core);
        mark_pool_connected(&core);
        for (payment, to) in [
            (5u64, platform.as_str()),
            (6, private.as_str()),
            (7, CORE_ADDRESS),
        ] {
            assert_eq!(
                core.send_from_pool(payment, to, 1_500, Kept::default()),
                Ok(())
            );
            let (id, result) = sent_event(&rx).await;
            assert_eq!(id, payment);
            failed(result, "The private pool is not connected yet");
            assert!(
                core.platform_sending
                    .lock()
                    .unwrap()
                    .apply(Vec::new(), 0)
                    .is_empty()
            );
        }
        assert!(!core.pool_busy.load(Ordering::Relaxed));
        let dir = core.paths.root.clone();
        core.chain.stop().await;
        let _ = std::fs::remove_dir_all(dir);
    }
}

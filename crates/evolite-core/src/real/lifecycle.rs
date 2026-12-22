//! Starting and stopping the chain, and the data folder: what a wallet's opening and closing leave behind.

use super::*;

impl Real {
    /// Inside a tokio runtime: the idle timer is a tokio instant.
    #[allow(
        clippy::too_many_lines,
        reason = "kept as one piece when the rule came in; split it when it next changes"
    )]
    pub(super) fn new(
        data_dir: PathBuf,
        wallet: String,
        out: Sender<Event>,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        let paths = Paths::new(data_dir, &wallet);
        let dirty = Arc::new(AtomicBool::new(true));
        let index = wallets::load(&paths.root);
        // A vault that cannot be read still exists: "Locked", and unlocking says why.
        let saved = match vault::load(&paths.vault) {
            Ok(file) => file.map(|f| f.meta),
            Err(_) => Some(VaultMeta {
                network: network().into(),
                wallet_id: String::new(),
                birth_height: 0,
                word_count: 0,
                created_at: 0,
            }),
        };
        let (journal, held_file) = held::payment_stores(&paths.journal, &paths.held);
        let mempool = mempool::MempoolSeen::new(paths.mempool.clone());
        let mined = mined::Mined::new(paths.mined.clone());
        let contact_scans = contact_scans::ContactScans::new(paths.contact_scans.clone());
        let gap_scans = contact_scans::ContactScans::new(paths.gap_scans.clone());
        let core_balance = core_balance::CoreBalance::new(paths.core_balance.clone());
        let contact_paid = Arc::new(contact_addresses::ContactAddresses::new(
            paths.contact_addresses.clone(),
        ));
        let contact_names = Arc::new(contact_names::ContactNames::new(
            paths.contact_names.clone(),
        ));
        let name_requests = Arc::new(name_requests::NameRequests::new(
            paths.name_requests.clone(),
        ));
        let hidden = Arc::new(hidden_requests::HiddenRequests::new(
            paths.hidden_requests.clone(),
        ));
        let resend_debt = Arc::new(resend_debt::ResendDebt::new(paths.contact_resend.clone()));
        let nft_series = Arc::new(nft_series::NftSeries::new(paths.nft_series.clone()));
        // Each series' one History line from what the file keeps — one stopped
        // in the middle or kept before its line was written has it too; one already there is
        // the same line, by its key.
        for s in nft_series.all() {
            if let Some(line) = journal::series_entry(&s) {
                journal.put(line);
            }
        }
        // The last run's finished plates do not come back. A write that fails leaves
        // them, each closable by hand, as before — said in the diagnostic journal, the
        // file's name only.
        if nft_series.close_finished().is_err() {
            crate::diag::record(crate::diag::Record::Storage {
                file: "nft-series.json".into(),
                op: "close_finished",
                error: "write",
            });
        }
        let pool_history = Arc::new(pool_history::PoolHistory::new(paths.pool_history.clone()));
        let pool_fees = Arc::new(evolite_local::pool_fees::PoolFees::new(
            &paths.root,
            crate::network::name(),
        ));
        let paths_apps = paths.connected_apps.clone();
        let password_each_send = security::load(&paths.root, &wallet);
        let large_spend = security::load_large(&paths.root, &wallet);
        let attempts =
            attempts::Attempts::read(&paths.root, index.wallets.iter().map(|r| r.id.as_str()));
        let tokens = ops::tokens::TokenState::new(&paths.tokens, &paths.root);
        let (unclear, poll_lifetime) = sent::Unclear::for_wallet();
        let registration = ops::registration::RegistrationState::new(paths.registration.clone());
        Self {
            wallet,
            index,
            notes: Arc::default(),
            voting: Arc::default(),
            budget: Default::default(),
            vote_lock: watch::channel(()).0,
            vote_batch: Arc::default(),
            backup_key: Default::default(),
            auto: Default::default(),
            own_scan: Default::default(),
            auto_file: Arc::new(ops::auto_backup::AutoStore::new(paths.auto_backup.clone())),
            payouts: Default::default(),
            first_seen: Default::default(),
            attempts,
            pending_origin: wallets::Origin::Created,
            switch_to: None,
            switch_opened: None,
            adding_from: None,
            adding_open: false,
            parked: None,
            password_each_send,
            large_spend,
            starting: None,
            stopped: None,
            start_tried: false,
            last_start: tokio::time::Instant::now(),
            attach: None,
            attach_failed: None,
            birth_hint: None,
            prices: prices::PriceWatch::new(journal.clone(), pool_history.clone()),
            journal,
            history_busy: Arc::new(AtomicBool::new(false)),
            lock_status: Arc::new(evolite_chain::lock_status::LockStatuses::new(
                paths.lock_status.clone(),
            )),
            fund_intents: Arc::new(evolite_chain::fund_intents::FundIntents::new(
                paths.fund_intents.clone(),
            )),
            kept_locks: Arc::new(evolite_chain::kept_locks::KeptLocks::new(
                paths.kept_locks.clone(),
            )),
            own_locks: Default::default(),
            lock_status_busy: Arc::new(AtomicBool::new(false)),
            fund_resume_failed: Default::default(),
            history_next: None,
            proposal_pages: Arc::default(),
            withdrawals_said: 0,
            contact_paid,
            name_requests,
            hidden,
            resend_debt,
            resend_run: Default::default(),
            nft_series,
            series_run: Default::default(),
            #[cfg(test)]
            series_chain: None,
            pool_history,
            pool_fees,
            address_book: address_book::AddressBook::new(paths.address_book.clone()),
            added_collections: evolite_local::json_file::Store::new(paths.collections.clone()),
            nft_search: Arc::new(evolite_local::json_file::Store::new(
                paths.nft_search.clone(),
            )),
            wallet_identities: Default::default(),
            trusted_issuers: evolite_local::json_file::Store::new(paths.trusted_issuers.clone()),
            paths,
            chain: Arc::new(Chain::default()),
            out,
            works: super::works::Works::new({
                let (dirty, wake) = (dirty.clone(), wake.clone());
                Arc::new(move || {
                    dirty.store(true, Ordering::Relaxed);
                    wake();
                })
            }),
            tip_seen: std::sync::Mutex::new((0, None)),
            tip_grew: std::sync::Mutex::new(snapshot::TipClock::new()),
            stale_noted: AtomicBool::new(false),
            dirty,
            wake,
            pending: None,
            saved,
            unlocked: None,
            restart: false,
            leftovers: false,
            receive_address: None,
            mempool,
            fresh_receive: true,
            advanced_features: false,
            fiat: Default::default(),
            fiat_task: None,
            update: Default::default(),
            update_task: None,
            wallet_opened: Default::default(),
            fiat_currency: None,
            disk: None,
            nodes: None,
            masternodes: None,
            registration,
            voting_list_loaded: false,
            core_v24: false,
            // The settings' default until the interface sends its own.
            auto_lock: Some(Duration::from_secs(15 * 60)),
            last_touch: tokio::time::Instant::now(),
            avatars: Default::default(),
            nfts: Default::default(),
            workshop: Default::default(),
            tokens,
            artist: None,
            art_base: None,
            names: Default::default(),
            names_asked: Default::default(),
            contact_names,
            names_cached: Default::default(),
            names_gate: Arc::new(tokio::sync::Semaphore::new(NAMES_AT_ONCE)),
            contacts: Vec::new(),
            name_search: Default::default(),
            identity_busy: Default::default(),
            unclear,
            _poll_lifetime: poll_lifetime,
            held_file,
            address_busy: Arc::new(AtomicBool::new(false)),
            shown_address_inputs: Vec::new(),
            pool_wallet: Arc::new(std::sync::Mutex::new(None)),
            keyed_tasks: Default::default(),
            pool_busy: Arc::new(AtomicBool::new(false)),
            private_sync: Default::default(),
            contact_channel: ContactsChannel::Unknown,
            contact_accounts_for: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            contact_accounts_busy: Arc::new(AtomicBool::new(false)),
            identities_found: Arc::new(AtomicBool::new(false)),
            identities_read: Default::default(),
            identities_complete: Arc::new(AtomicBool::new(false)),
            identity_search: Default::default(),
            discovery_run: Default::default(),
            balances_stale: Default::default(),
            names_stale: Default::default(),
            identity_links: Default::default(),
            credits_checked: Arc::new(AtomicBool::new(false)),
            credits_failed: Arc::new(AtomicBool::new(false)),
            credits_all_asked: Default::default(),
            phrase_check: None,
            stored_history: Vec::new(),
            mixed_rounds_said: Default::default(),
            stored_own: Default::default(),
            consumed_locks: std::collections::HashSet::new(),
            top_ups: Default::default(),
            history_read: None,
            pools_saved: None,
            held_since_kept: None,
            held_since_at: None,
            gap_looked: None,
            past_the_gap_from: None,
            spend_ask: None,
            gap_pending: Vec::new(),
            gap_scans,
            mined,
            contact_scans,
            coins_after_pass: None,
            shown_now: None,
            core_balance,
            rescanned_from: None,
            rescan_owed: None,
            outgoing: Default::default(),
            platform_sending: Default::default(),
            held_change: None,
            previews: Default::default(),
            apps: Arc::new(connected_apps::ConnectedApps::new(paths_apps)),
            this_keys: Default::default(),
            app_requests: Default::default(),
            next_app_request: Default::default(),
            app_reads: Default::default(),
        }
    }

    /// Starts this core's chain off the loop: first `old` — the chain of the core
    /// before — is stopped, after the start before it (`prev`) has ended, since both use the
    /// same SPV files; then what deleted wallets left is removed (`others`: the other wallets'
    /// folders too), and the chain starts over a clear folder. The loop meanwhile takes commands
    /// and sends snapshots; a start of the core's own that failed is tried again by the loop
    /// (not waited for inside the unlock).
    ///
    /// The store is this wallet's own (only the SPV files are shared): once every chain before
    /// `old` has let its store go (`before`, said by the start of `old`), it is opened while
    /// `prev` still runs, so what it has is shown at once (going back from "Add a
    /// wallet" waited for the adding chain's whole start, ≈50 s, with nothing to show). The loop
    /// passes `before` only when `old` is another wallet's chain: no store is open twice.
    pub(super) fn start_chain(
        &mut self,
        old: Option<Arc<Chain>>,
        prev: Option<tokio::task::JoinHandle<bool>>,
        before: Option<watch::Receiver<bool>>,
        others: bool,
    ) {
        self.chain.mark_starting();
        self.last_start = tokio::time::Instant::now();
        let (chain, paths, wallet) = (self.chain.clone(), self.paths.clone(), self.wallet.clone());
        let publish = self.publisher();
        let refresh = self.refresher();
        let (stopped, after) = watch::channel(false);
        self.stopped = Some(after);
        // A saved wallet's folder is no deleted one's leftovers: nothing removes it below.
        let ahead = before.filter(|_| paths.vault.exists());
        self.starting = Some(tokio::spawn(async move {
            let open_ahead = async {
                if let Some(mut before) = ahead
                    && before.wait_for(|stopped| *stopped).await.is_ok()
                    && chain.open(&paths.chain, publish.clone()).await.is_ok()
                    && chain.store_open()
                {
                    refresh();
                }
            };
            let stop_old = async {
                if let Some(prev) = prev {
                    let _ = prev.await;
                }
                if let Some(old) = old {
                    old.stop().await;
                }
            };
            tokio::join!(open_ahead, stop_old);
            // Every chain before this one has let its store go: the next one may open its own.
            let _ = stopped.send(true);
            if others {
                clear_other_leftovers(&paths.root, &wallet);
            }
            // A replaced chain starts nothing: the next core's start clears its folder after
            // stopping it. A store opened ahead holds the folder: a wallet deleted meanwhile cannot
            // be removed under it (that was tried for 10 s, holding up the next start) — it is not
            // started either, and the next start clears it.
            let clear = if chain.retired() {
                false
            } else if chain.store_open() {
                paths.vault.exists()
            } else {
                clear_leftovers(&paths).await
            };
            // The SPV files may still be let go by the stopped chain's last tasks: a
            // failed start is tried again at once for a while, then by the loop.
            let deadline = tokio::time::Instant::now() + START_AGAIN;
            while clear
                && !chain.retired()
                && chain.start(&paths.chain, publish.clone()).await.is_err()
                && tokio::time::Instant::now() < deadline
            {
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
            refresh();
            clear
        }));
    }

    /// The start under way has ended: what it found is taken (true then).
    pub(super) async fn start_ended(&mut self) -> bool {
        if !self.starting.as_ref().is_some_and(|t| t.is_finished()) {
            return false;
        }
        if let Some(task) = self.starting.take() {
            self.start_tried = task.await.unwrap_or(false);
            self.leftovers = !self.start_tried;
        }
        true
    }

    /// Waits up to `wait` for a start under way, and takes what it found.
    pub(super) async fn start_settled(&mut self, wait: Duration) {
        let Some(task) = self.starting.as_mut() else {
            return;
        };
        // A handle that has answered must not be polled again: its answer is taken here.
        if let Ok(answer) = tokio::time::timeout(wait, task).await {
            self.starting = None;
            self.start_tried = answer.unwrap_or(false);
            self.leftovers = !self.start_tried;
        }
    }

    /// No start under way and the last one failed (offline at launch, say, or a deleted
    /// wallet's files still held): tried again every [`RETRY_START`].
    pub(super) fn retry_start(&mut self) {
        // An onboarding over a parked chain starts its own once its wallet is written; the
        // parked one is the chain to keep trying meanwhile.
        if self.parked.is_some() {
            self.retry_parked_start();
            return;
        }
        let failed = !self.start_tried || self.chain.status().phase == Phase::Error;
        if self.starting.is_none()
            && !self.chain.running()
            && failed
            && self.last_start.elapsed() >= RETRY_START
        {
            self.start_chain(None, None, None, false);
        }
    }

    /// During an onboarding the parked chain is the one that reaches the network: one not
    /// running ("Add a wallet" while offline, say, or its start failed) is started again every
    /// [`RETRY_START`], with its own callbacks — else a new wallet would be born at 0 and a
    /// DashPay import would find nothing (should 1). Its folder is a saved wallet's:
    /// nothing is cleared. A start under way is not doubled; one retired by
    /// [`Self::start_after`] is not made.
    fn retry_parked_start(&mut self) {
        let wake = self.wake.clone();
        let root = self.paths.root.clone();
        let Some(parked) = self.parked.as_mut() else {
            return;
        };
        if parked.chain.running()
            || parked.starting.as_ref().is_some_and(|t| !t.is_finished())
            || parked.last_start.elapsed() < RETRY_START
        {
            return;
        }
        let chain = parked.chain.clone();
        let paths = Paths::new(root, &parked.wallet);
        let dirty = parked.dirty.clone();
        let publish: Arc<dyn Fn(&SyncStatus) + Send + Sync> = {
            let (dirty, wake) = (dirty.clone(), wake.clone());
            Arc::new(move |_: &SyncStatus| {
                dirty.store(true, Ordering::Relaxed);
                wake();
            })
        };
        chain.mark_starting();
        parked.last_start = tokio::time::Instant::now();
        // A finished start is replaced. Its answer, as [`Self::start_chain`]'s, is whether the
        // folder is clear (taken over on "Back" as `start_tried`), not whether it runs.
        parked.starting = Some(tokio::spawn(async move {
            let clear = !chain.retired() && paths.vault.exists();
            if clear {
                let _ = chain.start(&paths.chain, publish).await;
            }
            dirty.store(true, Ordering::Relaxed);
            wake();
            clear
        }));
    }

    /// The chain that reaches the network now: during an onboarding over a parked chain,
    /// that one (headers for a new wallet's birth, Platform for a DashPay import); else this
    /// core's own.
    pub(super) fn network_chain(&self) -> &Arc<Chain> {
        self.parked.as_ref().map_or(&self.chain, |p| &p.chain)
    }

    /// "Add a wallet": this core's chain and what goes with it, for the onboarding to keep
    /// running ([`Parked`]). Its keys are gone already (the loop locks the core first).
    fn park(&mut self) -> Parked {
        Parked {
            wallet: self.wallet.clone(),
            chain: std::mem::take(&mut self.chain),
            starting: self.starting.take(),
            stopped: self.stopped.take(),
            start_tried: self.start_tried,
            leftovers: self.leftovers,
            last_start: self.last_start,
            dirty: self.dirty.clone(),
            rescanned_from: self.rescanned_from,
            rescan_owed: self.rescan_owed.take(),
            pool_wallet: self.pool_wallet.clone(),
            pool_busy: self.pool_busy.clone(),
            contact_accounts_for: self.contact_accounts_for.clone(),
            contact_accounts_busy: self.contact_accounts_busy.clone(),
            keyed_tasks: self.keyed_tasks.clone(),
            identity_busy: self.identity_busy.clone(),
            unclear: self.unclear.clone(),
            fund_resume_failed: self.fund_resume_failed.clone(),
        }
    }

    /// "Back" (or the same wallet chosen again): the parked chain is this core's, running as
    /// it was — nothing stopped, nothing started, the store open all along.
    fn take_over(&mut self, parked: Parked) {
        debug_assert_eq!(parked.wallet, self.wallet);
        self.chain = parked.chain;
        self.starting = parked.starting;
        self.stopped = parked.stopped;
        self.start_tried = parked.start_tried;
        self.leftovers = parked.leftovers;
        self.last_start = parked.last_start;
        self.dirty = parked.dirty;
        self.dirty.store(true, Ordering::Relaxed);
        // Not asked again from the birth: the same run of the same chain.
        self.rescanned_from = parked.rescanned_from;
        // And the rescan asked before "Add a wallet", noted once it has run to its end.
        self.rescan_owed = parked.rescan_owed;
        self.pool_wallet = parked.pool_wallet;
        self.pool_busy = parked.pool_busy;
        if let Some(id) = *self.pool_wallet.lock().unwrap_or_else(|e| e.into_inner()) {
            self.private_sync.connected(id);
        }
        self.contact_accounts_for = parked.contact_accounts_for;
        self.contact_accounts_busy = parked.contact_accounts_busy;
        self.keyed_tasks = parked.keyed_tasks;
        // The same flag as before «Add a wallet», held by any task
        // still running from then.
        self.identity_busy = parked.identity_busy;
        self.unclear = parked.unclear;
        self.fund_resume_failed = parked.fund_resume_failed;
    }

    /// Any other way out of the onboarding: the parked chain is stopped — its SPV client shut
    /// down, then its wallets removed — and only then does this core's own start, as
    /// after a switch. `ahead`: this core's store may open while the parked chain
    /// stops, once the chains before it have let theirs go (another wallet's, never the
    /// parked one's).
    pub(super) fn start_after(&mut self, parked: Parked, ahead: bool) {
        // A start of the parked chain still waiting in line is not made.
        parked.chain.retire();
        let before = if ahead {
            open_ahead_after(&parked.wallet, &self.wallet, parked.stopped)
        } else {
            None
        };
        self.start_chain(Some(parked.chain), parked.starting, before, true);
    }

    /// The app closes: every chain of this core stops — its own and a parked one — after any
    /// start under way.
    pub(super) async fn shut_down(&mut self) {
        self.budget.stop().await;
        if let Some(task) = self.starting.take() {
            let _ = task.await;
        }
        self.chain.stop().await;
        if let Some(parked) = self.parked.take() {
            parked.chain.retire();
            if let Some(task) = parked.starting {
                let _ = task.await;
            }
            parked.chain.stop().await;
        }
    }

    /// The open wallet into platform-wallet once the store is open: the one saved there, so
    /// its identities, balance and history are shown at once, before the SPV client has
    /// started, or a new watch-only entry. The phrase is kept until the client runs:
    /// a client that does not start lets its store go, and the wallet goes into the next one.
    pub(super) async fn attach_wallet(&mut self) -> Result<(), String> {
        if !self.chain.store_open()
            || self
                .attach_failed
                .is_some_and(|at| at.elapsed() < RETRY_START)
        {
            return Ok(());
        }
        let (Some(seed), Some(open)) = (self.attach.as_ref(), self.unlocked.as_ref()) else {
            return Ok(());
        };
        // Read before the wallet is opened: once it runs, the client syncs this manager's.
        let running = self.chain.running();
        if !running && self.chain.wallet(&open.id).await.is_some() {
            // In already; the client is still starting.
            return Ok(());
        }
        match self
            .chain
            .open_wallet(seed_bytes(seed), open.meta.birth_height)
            .await
        {
            Ok((_id, _wallet)) => {
                #[cfg(feature = "demo")]
                if self.chain.has_training_peer() {
                    let keys = open
                        .keys
                        .as_ref()
                        .ok_or("training wallet keys are locked")?;
                    self.chain.load_training_wallet(&_wallet, keys).await?;
                }
                if running {
                    self.attach = None;
                }
                self.attach_failed = None;
                self.history_read = None;
                self.dirty.store(true, Ordering::Relaxed);
                Ok(())
            }
            Err(e) => {
                self.attach_failed = Some(tokio::time::Instant::now());
                Err(e)
            }
        }
    }
}

/// The resync asked for last run, before anything opens: the headers, filters and
/// masternode lists (`spv`) and the wallet's store (with SQLite's `-wal` and `-shm`) go, so
/// sync starts from scratch and the wallet is scanned again from its birth at the unlock. The
/// vault, the names of identities being made, the Platform journal, contacts' addresses and
/// the payment notes stay — none of them comes back from the chain. Returns whether it cleared.
pub fn resync_on_start(paths: &Paths) -> std::io::Result<bool> {
    if !paths.resync.exists() {
        return Ok(false);
    }
    let gone = |r: std::io::Result<()>| match r {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    };
    gone(std::fs::remove_dir_all(&paths.chain.spv))?;
    // The network's contracts with it — read again from Platform. Nothing has
    // opened it yet at this point (review condition 5: an open SQLite file is not deleted on
    // Windows).
    if let Some(dir) = evolite_chain::contracts::path_beside_spv(&paths.chain.spv).parent() {
        gone(std::fs::remove_dir_all(dir))?;
    }
    for suffix in ["", "-wal", "-shm"] {
        let mut file = paths.chain.store.clone().into_os_string();
        file.push(suffix);
        gone(std::fs::remove_file(file))?;
        // The pool's notes are read again from Platform with the rest.
        let mut file = paths.pool.clone().into_os_string();
        file.push(suffix);
        gone(std::fs::remove_file(file))?;
    }
    // Platform is read back from the start; what the journal holds stays.
    gone(std::fs::remove_file(&paths.platform_sync))?;
    // The tokens' history too: its documents keep their keys, nothing doubles.
    gone(std::fs::remove_file(&paths.token_history))?;
    // The DashPay backfill record vouches for a scan that is gone with the store; the
    // spent-coin claims are read from the store itself and go with it.
    gone(std::fs::remove_file(store::backfill_file(
        &paths.chain.store,
    )))?;
    std::fs::remove_file(&paths.resync)?;
    Ok(true)
}

/// The open wallet `id` in platform-wallet, or why not, in the interface's terms.
pub(super) async fn loaded(
    chain: &Chain,
    id: &WalletId,
) -> Result<Arc<platform_wallet::PlatformWallet>, CoreError> {
    // Still starting: the wallet is open, its sync not yet — "wait for the sync".
    if !chain.running() {
        return Err(CoreError::NotSynced);
    }
    chain
        .wallet(id)
        .await
        .ok_or_else(|| CoreError::NotAvailable(NOT_LOADED.into()))
}

/// The data folder for this process alone: an exclusive lock on `evolite.lock` in it, held
/// while the returned file lives (the OS lets go if the process dies). `Ok(None)`: another
/// evolite has it — two writers on one store and one vault would corrupt them. Its folders are
/// put right here too, once per start.
pub fn lock_data_dir(data_dir: &std::path::Path) -> std::io::Result<Option<std::fs::File>> {
    folders::create(data_dir)?;
    folders::repair(data_dir);
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(data_dir.join("evolite.lock"))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(std::fs::TryLockError::Error(e)) => Err(e),
    }
}

/// Whether a wallet's vault is known to be gone — the system says «not found». An
/// error reading it (a network drive, an access rule, an antivirus holding the file) is not
/// «gone»: `Path::exists` said false for any error, and the folder went with its vault.
pub(super) fn vault_gone(probe: std::io::Result<bool>) -> bool {
    matches!(probe, Ok(false))
}

/// A wallet folder without its vault is what a deletion left: the store, names,
/// journal and contacts' addresses of a wallet no longer here. Removed before a store opens
/// over them — tried for a while, since tasks of the deleted wallet may still be letting go.
/// Returns whether nothing is left.
pub(super) async fn clear_leftovers(paths: &Paths) -> bool {
    let Some(folder) = paths.vault.parent() else {
        return true;
    };
    // Only a vault known to be gone; one that could not be read keeps the folder.
    if !vault_gone(paths.vault.try_exists()) || !folder.exists() {
        return true;
    }
    for _ in 0..40 {
        match std::fs::remove_dir_all(folder) {
            Ok(()) => return true,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return true,
            Err(_) => tokio::time::sleep(Duration::from_millis(250)).await,
        }
    }
    false
}

/// When the next core may open its store ahead of its SPV client ([`Real::start_chain`]): only when
/// the core before had another wallet. The same wallet again (a restart after a delete that failed,
/// say) waits for the chain before to let its store go: one store is never open twice.
pub(super) fn open_ahead_after(
    from: &str,
    to: &str,
    before: Option<watch::Receiver<bool>>,
) -> Option<watch::Receiver<bool>> {
    before.filter(|_| from != to)
}

/// The replaced core's chain, for the core replacing it (`new`, made by the loop; `old` is
/// locked): with the tip it saw, a new wallet's birth.
/// - `adding` ("Add a wallet" asked in `old`): parked in the onboarding, running;
/// - an onboarding over a parked chain, back to that chain's wallet: `new` takes it as it is;
///   to any other wallet: it stops first, then `new` starts its own (its store opened ahead
///   when the chains before have let theirs go). The onboarding's own chain never started;
/// - else, as before: `old`'s chain stops off the loop, then `new`'s starts,
///   its store opened ahead only for another wallet.
pub(super) fn hand_on_chain(old: &mut Real, new: &mut Real, adding: bool) {
    // Each wallet's pool passes go on with the chain that follows, whichever.
    let pool = old.network_chain().pool_counts();
    hand_on(old, new, adding);
    new.network_chain().carry_pool_counts(pool);
}

fn hand_on(old: &mut Real, new: &mut Real, adding: bool) {
    new.birth_hint = old
        .network_chain()
        .status()
        .headers
        .map(|h| h.height)
        .max(old.birth_hint);
    if adding {
        new.parked = Some(old.park());
        return;
    }
    if let Some(parked) = old.parked.take() {
        old.chain.retire();
        if parked.wallet == new.wallet {
            new.take_over(parked);
            // The onboarding's empty folder, which a start would have cleared.
            clear_other_leftovers(&new.paths.root, &new.wallet);
        } else {
            new.start_after(parked, true);
        }
        return;
    }
    let (chain, prev) = (old.chain.clone(), old.starting.take());
    // A start of this chain still waiting in line is not made: the next core's start follows
    // it (switching on before one ended).
    chain.retire();
    let before = open_ahead_after(&old.wallet, &new.wallet, old.stopped.take());
    new.start_chain(Some(chain), prev, before, true);
}

/// The wallet to open: the one open last (or the first) of the index, else a new folder for
/// the onboarding — it becomes a wallet once its vault is written there.
pub(super) fn opening_wallet(data_dir: &std::path::Path) -> String {
    wallets::load(data_dir)
        .current()
        .map(|r| r.id.clone())
        .unwrap_or_else(|| wallets::new_id(data_dir))
}

/// What deleted wallets (or onboardings left halfway) left in `wallets/<network>/`: folders
/// without a vault, other than `keep` — the one about to open. Best effort: a folder still held
/// is tried again at the next start or switch. Only a wallet's folder by its name
/// ([`wallets::is_id`]) — not one the person put there — and only with its vault known to be
/// gone, not unread.
pub(super) fn clear_other_leftovers(data_dir: &std::path::Path, keep: &str) {
    let Ok(entries) = std::fs::read_dir(wallets::network_dir(data_dir)) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_str();
        if path.is_dir()
            && name.is_some_and(wallets::is_id)
            && name != Some(keep)
            && vault_gone(path.join("wallet.json").try_exists())
        {
            let _ = std::fs::remove_dir_all(&path);
        }
    }
}

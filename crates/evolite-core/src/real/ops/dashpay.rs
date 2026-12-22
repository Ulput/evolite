//! DashPay: contact requests, the profile, contacts' accounts and names.

use crate::real::*;

impl Real {
    /// What every DashPay write needs: the open wallet's id and keys, and proofs that can be
    /// checked.
    pub(in crate::real) fn dashpay_ready(
        &self,
    ) -> Result<(WalletId, key_wallet::Wallet), CoreError> {
        let open = self
            .unlocked
            .as_ref()
            .ok_or(CoreError::NotAvailable(tr!("The wallet is locked").into()))?;
        let keys = open
            .keys
            .clone()
            .ok_or(CoreError::NotAvailable(tr!("The keys are not open").into()))?;
        if !self.chain.platform_ready() {
            return Err(CoreError::NotSynced);
        }
        Ok((open.id, keys))
    }

    pub(in crate::real) fn add_contact(
        &self,
        name: &str,
        terms: ContactTerms,
    ) -> Result<(), CoreError> {
        self.request(ContactAction::Add(dpns::label(name)?), terms)
    }

    pub(in crate::real) fn contact_job(&self, job: ContactJob) -> Result<(), CoreError> {
        let identity_id = match &job {
            ContactJob::Accept(terms) => &terms.peer,
            ContactJob::Hide(id) => id,
        };
        let peer = Identifier::from_string(identity_id, Encoding::Base58)
            .map_err(|_| CoreError::NameNotFound)?;
        if let ContactJob::Accept(terms) = job {
            let contact = self
                .contacts
                .iter()
                .find(|c| c.identity_id == terms.peer)
                .filter(|c| c.state != ContactState::Outgoing)
                .ok_or(CoreError::PrivateContact(PrivateContactError::Changed))?;
            return self.request(
                ContactAction::Accept {
                    peer,
                    handle: contact.handle(),
                    private: contact.received_privately,
                },
                terms,
            );
        }
        let (id, _) = self.dashpay_ready()?;
        let chain = self.chain.clone();
        let hidden = self.hidden.clone();
        let refresh = self.refresher();
        self.answer_later("task:contact_job", async move {
            let result = async {
                let wallet = loaded(&chain, &id).await?;
                // Kept outside the store too: a resync removes the store.
                hidden
                    .add(&b58(&peer))
                    .map_err(|e| CoreError::Failed(e.to_string()))?;
                chain
                    .hide_request(&wallet, peer)
                    .await
                    .map_err(dashpay_failure)
            }
            .await;
            refresh();
            contact_answer(result.map(|()| DoneWhat::Contact))
        });
        Ok(())
    }

    /// The credit fee table cannot estimate an Orchard payment. Even a refused
    /// write must not create a diagnostic identity-credit quote for it.
    pub(in crate::real) fn has_price_quote(&self, op: &Spend) -> bool {
        match op {
            Spend::CreateProposal { .. } | Spend::ProposalVote { .. } => false,
            Spend::AddContact { terms, .. } => {
                self.contact_channel == ContactsChannel::Public
                    && terms.channel == self.contact_channel
                    && terms.payer == ContactPayer::IdentityCredits
            }
            Spend::AcceptContact { terms } => {
                self.contact_channel != ContactsChannel::Unknown
                    && terms.channel == self.contact_channel
                    && terms.payer == ContactPayer::IdentityCredits
                    && self
                        .contacts
                        .iter()
                        .any(|c| c.identity_id == terms.peer && !c.received_privately)
            }
            _ => true,
        }
    }

    /// The reviewed payment source and acting identity are fixed before name resolution.
    fn request(&self, action: ContactAction, terms: ContactTerms) -> Result<(), CoreError> {
        let (id, keys) = self.dashpay_ready()?;
        let pinned = self.shown_now(id).ok_or(CoreError::NotSynced)?;
        let channel = self.contact_channel;
        let private = action
            .reviewed_payment(&terms, &b58(&pinned), channel)
            .map_err(CoreError::PrivateContact)?;
        if self.unclear.requests_on_their_way(&b58(&pinned)) {
            return Err(super::resend::request_on_its_way());
        }
        let seed = if private {
            if !cfg!(feature = "pool") {
                return Err(CoreError::PrivateContact(PrivateContactError::Unsupported));
            }
            let seed = self
                .unlocked
                .as_ref()
                .and_then(|open| open.seed.as_ref())
                .ok_or(CoreError::PrivateContact(PrivateContactError::KeysMissing))?;
            self.claim_pool_operation()?;
            Some(Arc::downgrade(seed))
        } else {
            None
        };
        let request = Request {
            terms,
            chain: self.chain.clone(),
            id,
            keys,
            pinned,
            channel,
            seed,
            locked: self.vote_lock.subscribe(),
            sync: self.private_sync.clone(),
            unclear: self.unclear.clone(),
            journal: self.journal.clone(),
        };
        let refresh = self.refresher();
        let job = async move {
            let sync = request.sync.clone();
            let peer = request.terms.peer.clone();
            let result = request.send(action).await;
            if matches!(
                result,
                Err(CoreError::PrivateContact(
                    PrivateContactError::Pending | PrivateContactError::PairHeld
                ))
            ) && let Ok(peer) = Identifier::from_string(&peer, Encoding::Base58)
            {
                sync.recheck(pinned, peer);
            }
            refresh();
            result
        };
        if private {
            self.pool_job("private_contact", job, contact_answer);
        } else {
            self.answer_later("task:contact_job", async move { contact_answer(job.await) });
        }
        Ok(())
    }

    /// Writes the profile in the background. A picture's link is downloaded first: its hash
    /// goes into the profile, so contacts can check they see the same picture.
    pub(in crate::real) fn save_profile(
        &self,
        display: String,
        about: String,
        avatar_url: Option<String>,
    ) -> Result<(), CoreError> {
        if display.chars().count() > 25 || about.chars().count() > 140 {
            return Err(CoreError::NotAvailable(
                tr!("Name up to 25 characters, “About” up to 140").into(),
            ));
        }
        if avatar_url
            .as_deref()
            .is_some_and(|u| !u.trim().starts_with("https://"))
        {
            return Err(CoreError::NotAvailable(
                tr!("The picture link must start with https://").into(),
            ));
        }
        let (id, keys) = self.dashpay_ready()?;
        let chain = self.chain.clone();
        let refresh = self.refresher();
        let journal = self.journal.clone();
        let unclear = self.unclear.clone();
        // The identity the screen shows when the command comes: the task checks, pays
        // and signs as it even if the choice moves while it runs, and refuses if it is gone.
        let pinned = self.shown_now(id);
        self.answer_later("task:save_profile", async move {
            let result = async {
                let avatar = match avatar_url {
                    Some(url) => {
                        let fetch = url.clone();
                        let bytes = tokio::task::spawn_blocking(move || avatars::download(&fetch))
                            .await
                            .map_err(|e| CoreError::Failed(e.to_string()))?
                            .map_err(|e| {
                                CoreError::NotAvailable(format!(
                                    tr!("The picture did not download: {e}"),
                                    e = e
                                ))
                            })?;
                        Some((url, bytes))
                    }
                    None => None,
                };
                let wallet = loaded(&chain, &id).await?;
                let (acting, me) =
                    pinned_acting(&wallet, pinned)
                        .await
                        .ok_or(CoreError::NotAvailable(
                            tr!("The wallet has no identity").into(),
                        ))?;
                // An earlier profile not known to have gone through may still land:
                // created again on a read that does not show it yet, the unique index refuses
                // it with a fee.
                if unclear.on_their_way(&acting, |p| matches!(p.watch, sent::Watch::Profile)) {
                    return Err(profile_on_its_way());
                }
                let before = chain.identity_credits(&wallet, &me, false).await;
                if let Err(e) = chain
                    .save_profile(&wallet, &keys, &me, display, about, avatar)
                    .await
                {
                    if sent::refused_before(&e) {
                        return Err(dashpay_failure(e));
                    }
                    return Err(unclear.not_seen(sent::Pending::new(
                        acting.clone(),
                        sent::Watch::Profile,
                        None,
                        before,
                        Some(acting),
                    )));
                }
                let after = chain.identity_credits(&wallet, &me, true).await;
                journal.add(journal::Entry {
                    at: now(),
                    what: journal::What::Profile,
                    spent: write_cost(before, after).0,
                    cost_known: write_cost(before, after).1,
                    moved: 0,
                    identity: Some(acting),
                    ..Default::default()
                });
                Ok(())
            }
            .await;
            refresh();
            Event::Done {
                what: DoneWhat::Profile,
                result,
                ask: None,
            }
        });
        Ok(())
    }

    /// Once the wallet is attached after the unlock, the receiving accounts queued in the
    /// store are built with the phrase's keys, before the network, and a contact's coin the
    /// store's early load filed in account 0 goes to its own account: «Max» takes it again.
    pub(in crate::real) fn rehome_contact_coins(&self) {
        let Some((id, Some(keys))) = self.unlocked.as_ref().map(|o| (o.id, o.keys.clone())) else {
            return;
        };
        let chain = self.chain.clone();
        let dirty = self.dirty.clone();
        let wake = self.wake.clone();
        let task = tokio::spawn(async move {
            let Some(wallet) = chain.wallet(&id).await else {
                return;
            };
            if chain
                .rehome_contact_coins(&wallet, &keys)
                .await
                .is_ok_and(|moved| moved > 0)
            {
                dirty.store(true, Ordering::Relaxed);
                wake();
            }
        });
        // The keys go with the lock.
        self.keyed_tasks
            .add(super::keyed::CONTACT_COINS, task.abort_handle());
    }

    /// Builds the key accounts of the established contacts in the background once the DashPay
    /// sync has found them: a payment to a contact is named by its @name, and counted in
    /// its payments, also in a wallet restored from its phrase and before any payment in this
    /// run. Again when more contacts are established; a failure is tried on a later round.
    pub(in crate::real) fn build_contact_accounts(&self) {
        let Some((id, Some(keys))) = self.unlocked.as_ref().map(|o| (o.id, o.keys.clone())) else {
            return;
        };
        let established = self
            .contacts
            .iter()
            .filter(|c| c.state == ContactState::Established)
            .count();
        if established <= self.contact_accounts_for.load(Ordering::Relaxed)
            || self.contact_accounts_busy.swap(true, Ordering::Relaxed)
        {
            return;
        }
        let chain = self.chain.clone();
        let built = self.contact_accounts_for.clone();
        let busy = self.contact_accounts_busy.clone();
        let dirty = self.dirty.clone();
        let wake = self.wake.clone();
        // Claim the due private pass before the public sweep and account drain.
        // A pool that cannot be read must not stop legacy accounts being built.
        let scan = self.private_sync.start(id, self.contact_channel);
        let working = self.work(PlatformWork::Contacts);
        let task = tokio::spawn(async move {
            let wallet = chain.wallet(&id).await;
            if let Some(scan) = scan {
                scan.run(&chain, wallet.as_deref(), &keys).await;
                dirty.store(true, Ordering::Relaxed);
                wake();
            }
            let accounts = match wallet {
                Some(wallet) => chain.build_contact_accounts(&wallet, &keys).await.ok(),
                None => None,
            };
            drop(working);
            if accounts.is_some() {
                // The history names the contacts' payments with what was built.
                dirty.store(true, Ordering::Relaxed);
                wake();
            }
            if contact_accounts_done(established, accounts) {
                built.store(established, Ordering::Relaxed);
            } else {
                // Not every contact has its account yet (the sweep or a contact's key was not
                // there): tried again, not before a pause.
                tokio::time::sleep(CONTACT_ACCOUNTS_RETRY).await;
            }
            busy.store(false, Ordering::Relaxed);
        });
        // The keys go with the lock (its «busy» is set back there).
        self.keyed_tasks
            .add(super::keyed::CONTACT_ACCOUNTS, task.abort_handle());
    }

    /// Asks Platform for the DPNS names of contacts not asked about yet. An ask that failed (no
    /// proofs yet, the network) is asked again half a minute later: without its name a contact
    /// cannot be paid or found by name.
    ///
    /// Nothing before the masternode lists are in: the read would fail its proof and
    /// get DAPI nodes banned, every half minute for each contact. None is marked asked, so the
    /// snapshot that comes once they are in (the sync status changes) asks them all.
    pub(in crate::real) fn ask_names(&mut self, ids: Vec<String>) {
        if !self.chain.platform_ready() {
            return;
        }
        let ids: Vec<String> = {
            let mut asked = self.names_asked.lock().unwrap_or_else(|e| e.into_inner());
            ids.into_iter()
                .filter(|id| asked.insert(id.clone()))
                .collect()
        };
        if ids.is_empty() {
            return;
        }
        // The batch's line once its last name is in.
        let cached = self
            .names_cached
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .len() as u32;
        let batch = Arc::new(NameBatch {
            asked: ids.len() as u32,
            cached,
            left: std::sync::atomic::AtomicU32::new(ids.len() as u32),
            started: std::time::Instant::now(),
        });
        for id in ids {
            let chain = self.chain.clone();
            let names = self.names.clone();
            let asked = self.names_asked.clone();
            let kept = self.contact_names.clone();
            let cached = self.names_cached.clone();
            let gate = self.names_gate.clone();
            let batch = batch.clone();
            let refresh = self.refresher();
            let working = self.work(PlatformWork::Names);
            tokio::spawn(async move {
                let Ok(identifier) = Identifier::from_string(&id, Encoding::Base58) else {
                    batch.one_done();
                    return;
                };
                // At most NAMES_AT_ONCE at a time.
                let turn = gate.acquire_owned().await;
                // Within its limit: a read that hangs gives its turn back.
                let read = {
                    let chain = chain.clone();
                    async move { chain.name_of(identifier).await }
                };
                let read = turn::timed(
                    "contact_name_read",
                    super::names::read_within(super::names::NAME_WAIT, read),
                )
                .await;
                drop(turn);
                drop(working);
                match read {
                    Ok(name) => {
                        kept.keep(&id, name.clone(), now());
                        cached.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
                        names
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .insert(id, name);
                        batch.one_done();
                    }
                    Err(_) => {
                        batch.one_done();
                        tokio::time::sleep(NAME_RETRY).await;
                        asked.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
                    }
                }
                refresh();
            });
        }
    }

    /// At the unlock: the contacts' names kept on this computer, shown until the network's come.
    /// Each is read from the network all the same.
    pub(in crate::real) fn seed_contact_names(&self) {
        let kept = self.contact_names.all();
        if kept.is_empty() {
            return;
        }
        let mut names = self.names.lock().unwrap_or_else(|e| e.into_inner());
        let mut cached = self.names_cached.lock().unwrap_or_else(|e| e.into_inner());
        for (id, name) in kept {
            if !names.contains_key(&id) {
                names.insert(id.clone(), name);
                cached.insert(id);
            }
        }
        crate::diag::fresh("contacts_named", "store");
    }
}

/// One `ask_names` call's reads, for its `contact_names` line and the `fresh` one.
struct NameBatch {
    asked: u32,
    cached: u32,
    left: std::sync::atomic::AtomicU32,
    started: std::time::Instant,
}

impl NameBatch {
    fn one_done(&self) {
        if self.left.fetch_sub(1, Ordering::Relaxed) == 1 {
            crate::diag::record(crate::diag::Record::ContactNames {
                asked: self.asked,
                cached: self.cached,
                ms: self.started.elapsed().as_millis() as u64,
            });
            crate::diag::fresh("contacts_named", "network");
        }
    }
}

enum ContactAction {
    Add(String),
    Accept {
        peer: Identifier,
        handle: String,
        private: bool,
    },
}

impl ContactAction {
    fn reviewed_payment(
        &self,
        terms: &ContactTerms,
        owner: &str,
        channel: ContactsChannel,
    ) -> Result<bool, PrivateContactError> {
        match self {
            // DPNS must still resolve to this peer before any write.
            Self::Add(_) => terms.verify(owner, &terms.peer, channel, None)?,
            Self::Accept { peer, private, .. } => {
                terms.verify(owner, &b58(peer), channel, Some(*private))?
            }
        }
        let private = self.private_payment(channel)?;
        if private != (terms.payer == ContactPayer::PrivatePool) {
            return Err(PrivateContactError::Changed);
        }
        Ok(private)
    }

    fn private_payment(&self, channel: ContactsChannel) -> Result<bool, PrivateContactError> {
        match (channel, self) {
            (ContactsChannel::Unknown, _) => Err(PrivateContactError::Network),
            (ContactsChannel::Public, Self::Accept { private: true, .. }) => {
                Err(PrivateContactError::NeedsPrivateReply)
            }
            (ContactsChannel::Public, _) => Ok(false),
            (ContactsChannel::Private, Self::Add(_)) => Ok(true),
            (ContactsChannel::Private, Self::Accept { private, .. }) => Ok(*private),
        }
    }

    async fn resolve(&self, chain: &Arc<Chain>) -> Result<Identifier, CoreError> {
        let label = match self {
            Self::Accept { peer, .. } => return Ok(*peer),
            Self::Add(label) => label.clone(),
        };
        let to = super::names::within(chain, |c| async move { c.resolve_name(&label).await })
            .await
            .map_err(read_failure)?
            .ok_or(CoreError::NameNotFound)?;
        Identifier::from_string(&to, Encoding::Base58).map_err(|_| CoreError::NameNotFound)
    }
}

fn contact_answer(result: Result<DoneWhat, CoreError>) -> Event {
    Event::Done {
        what: result.as_ref().copied().unwrap_or(DoneWhat::Contact),
        result: result.map(|_| ()),
        ask: None,
    }
}

struct Request {
    terms: ContactTerms,
    chain: Arc<Chain>,
    id: WalletId,
    keys: key_wallet::Wallet,
    pinned: Identifier,
    channel: ContactsChannel,
    // A name lookup must not keep the seed alive after a lock.
    seed: Option<std::sync::Weak<Seed>>,
    locked: watch::Receiver<()>,
    sync: super::private_contacts::ContactSync,
    unclear: sent::Unclear,
    journal: Arc<journal::Journal>,
}

impl Request {
    async fn send(self, action: ContactAction) -> Result<DoneWhat, CoreError> {
        let wallet = loaded(&self.chain, &self.id).await?;
        let other = action.resolve(&self.chain).await?;
        if b58(&other) != self.terms.peer {
            return Err(CoreError::PrivateContact(PrivateContactError::Changed));
        }
        let (me, from) = pinned_acting(&wallet, Some(self.pinned))
            .await
            .ok_or(CoreError::NotSynced)?;
        if let ContactAction::Add(label) = &action {
            let standing = Chain::contact_standing(&wallet, &from, &other)
                .await
                .map_err(private_failure)?;
            if let Some(why) = repeat_request(standing, label) {
                return Err(CoreError::NotAvailable(why));
            }
        }
        if self.unclear.requests_on_their_way(&me) {
            return Err(super::resend::request_on_its_way());
        }
        let private = self.seed.is_some();
        if self.channel == ContactsChannel::Private {
            let mut ready = self.chain.private_contact_readiness(&wallet, &from).await;
            self.sync.apply(&from, &mut ready);
            if ready.channel != self.channel {
                return Err(CoreError::PrivateContact(PrivateContactError::Network));
            }
            self.chain
                .check_contact_pair(&wallet, &from, &other, &ready, private)
                .await
                .map_err(CoreError::PrivateContact)?;
        }
        let before = if private {
            None
        } else {
            self.chain.identity_credits(&wallet, &from, false).await
        };
        let result = {
            // Another task can still have a strong seed reference after lock.
            // A lookup that outlived its session must not start a payment.
            if !matches!(self.locked.has_changed(), Ok(false)) {
                return Err(CoreError::NotSynced);
            }
            let provide = || {
                if !matches!(self.locked.has_changed(), Ok(false)) {
                    return None;
                }
                Some(chain::ContactSeed(self.seed.as_ref()?.upgrade()?))
            };
            let approval = chain::ContactApproval {
                expected: self.channel,
                locked: &self.locked,
                seed: private.then_some(&provide as chain::ContactSeedProvider<'_>),
            };
            match &action {
                ContactAction::Add(_) => {
                    self.chain
                        .add_contact(&wallet, &self.keys, approval, &from, other)
                        .await
                }
                ContactAction::Accept { .. } => {
                    self.chain
                        .accept_contact(&wallet, &self.keys, approval, &from, other)
                        .await
                }
            }
        };
        let write = contact_outcome(result, private, |error| {
            contact_not_seen(&self.unclear, error, me, before)
        })?;
        let entry = match write {
            chain::ContactWrite::Private => {
                let handle = match &action {
                    ContactAction::Add(label) => format!("@{label}"),
                    ContactAction::Accept { handle, .. } => handle.clone(),
                };
                platform_history::private_request(
                    &from,
                    &other,
                    &handle,
                    now(),
                    matches!(action, ContactAction::Accept { .. }),
                )
            }
            chain::ContactWrite::Adopted => {
                self.sync.reread_history();
                return Ok(if matches!(action, ContactAction::Accept { .. }) {
                    DoneWhat::ContactAlreadyAnswered
                } else {
                    DoneWhat::Contact
                });
            }
            chain::ContactWrite::Public => {
                let after = self.chain.identity_credits(&wallet, &from, true).await;
                let (spent, known) = write_cost(before, after);
                let entry = match action {
                    ContactAction::Add(label) => {
                        platform_history::sent_request(&from, &other, &label, now(), spent)
                    }
                    ContactAction::Accept { handle, .. } => {
                        platform_history::accepted_request(&from, &other, &handle, now(), spent)
                    }
                };
                costed(entry, known)
            }
            chain::ContactWrite::Pending => {
                return Err(CoreError::PrivateContact(PrivateContactError::Pending));
            }
        };
        // A background pass may have recorded the same direction first.
        if self.journal.record_contact_request(entry).is_err() {
            crate::diag::platform_failed("contact_history", "Persistence");
            self.sync.reread_history();
        }
        Ok(DoneWhat::Contact)
    }
}

fn private_failure(error: chain::ContactError) -> CoreError {
    CoreError::PrivateContact(match error {
        chain::ContactError::Private(reason) => reason,
        chain::ContactError::Public(_) => PrivateContactError::Network,
    })
}

/// A private uncertainty can only be settled by a store read. Never install a
/// credit resend watch or treat an unconfirmed payment as a delivered request.
fn contact_outcome(
    result: Result<chain::ContactWrite, chain::ContactError>,
    private: bool,
    public_error: impl FnOnce(String) -> CoreError,
) -> Result<chain::ContactWrite, CoreError> {
    use chain::{ContactError, ContactWrite};
    match result {
        Ok(ContactWrite::Pending) => Err(CoreError::PrivateContact(PrivateContactError::Pending)),
        Err(ContactError::Public(error)) if !private => Err(public_error(error)),
        Err(error) => Err(private_failure(error)),
        Ok(write) => Ok(write),
    }
}

/// An identity in base58, as `Unclear` keys its writes.
fn b58(id: &Identifier) -> String {
    id.to_string(Encoding::Base58)
}

/// Said while an earlier save of the profile may still land.
pub(in crate::real) fn profile_on_its_way() -> CoreError {
    CoreError::NotAvailable(
        tr!("The earlier save of the profile may still go through: wait two minutes, then look at the profile again").into(),
    )
}

/// A contact request from `me` ended with `error`: refused before it went out,
/// said so; else not known — kept as the resend keeps its own (`Watch::ContactRequest`), and
/// any request of `me` waits its quiet.
fn contact_not_seen(
    unclear: &sent::Unclear,
    error: String,
    me: String,
    before: Option<u64>,
) -> CoreError {
    if sent::refused_before(&error) {
        return dashpay_failure(error);
    }
    unclear.not_seen(sent::Pending::new(
        me.clone(),
        sent::Watch::ContactRequest,
        None,
        before,
        Some(me),
    ))
}

pub(in crate::real) fn repeat_request(state: Option<ContactState>, label: &str) -> Option<String> {
    match state? {
        ContactState::Established => Some(format!(
            tr!("@{label} is already in your contacts"),
            label = label
        )),
        ContactState::Outgoing => Some(format!(
            tr!(
                "The request to @{label} is already sent — waiting for the answer, no new one is needed"
            ),
            label = label
        )),
        ContactState::Incoming => None,
    }
}

/// Whether the key accounts of `established` contacts are all there (`accounts` built, `None`
/// when the try failed): only then is the count kept and no more tries made. A try
/// that read no contact's key (the sweep had not queued them) is not success.
pub(in crate::real) fn contact_accounts_done(established: usize, accounts: Option<usize>) -> bool {
    accounts.is_some_and(|built| built >= established)
}

/// What O5 shows for a phrase imported from DashPay: its identity, credits, keys, name
/// and contacts, read from Platform with proofs. `None` — and the onboarding goes straight on —
/// when the phrase has no identity, or Platform could not be read in time.
pub(in crate::real) async fn scan_dashpay(
    chain: &Chain,
    keys: &key_wallet::Wallet,
) -> Option<DashPayScan> {
    let ready = turn::timed("gate_dashpay_scan", chain.until_platform_ready());
    tokio::time::timeout(DASHPAY_SCAN_WAIT, ready).await.ok()?;
    let found = chain.scan_dashpay(keys).await.ok()?;
    dashpay_scan_of(found)
}

/// O5's rows from what [`Chain::scan_dashpay`] found; nothing without an identity. Core
/// balances are not known before the wallet's own sync.
pub(in crate::real) fn dashpay_scan_of(found: chain::DashPayFound) -> Option<DashPayScan> {
    let (id, credits, keys) = found.identity?;
    Some(DashPayScan {
        core: 0,
        core_addresses_used: 0,
        identity_id: Some(id),
        identity_credits: identity::credits_as_duffs(credits),
        identity_keys: keys,
        name: found.name,
        contacts: found.contacts,
        coinjoin: None,
        core_known: false,
    })
}

/// A failed DashPay write, in the interface's terms.
pub(in crate::real) fn dashpay_failure(text: String) -> CoreError {
    super::super::platform_failure(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn private_contact_sends_do_not_quote_the_legacy_credit_fee() {
        let mut core = crate::real::tests::core_with_vault("private-contact-price", "pw");
        let add = Spend::AddContact {
            name: "peer".into(),
            terms: evolite_api::ContactTerms::new(
                "owner",
                "peer",
                evolite_api::ContactsChannel::Public,
                None,
            ),
        };
        assert!(!core.has_price_quote(&add));
        core.contact_channel = ContactsChannel::Public;
        assert!(core.has_price_quote(&add));
        core.contact_channel = ContactsChannel::Private;
        assert!(!core.has_price_quote(&add));
    }

    #[test]
    fn private_contact_pending_never_installs_a_credit_watch() {
        use chain::{ContactError, ContactWrite};
        for result in [
            Ok(ContactWrite::Pending),
            Err(ContactError::Private(PrivateContactError::Pending)),
        ] {
            assert_eq!(
                contact_outcome(result, true, |_| panic!("credit watch")),
                Err(CoreError::PrivateContact(PrivateContactError::Pending))
            );
        }
        assert_eq!(
            contact_outcome(Err(ContactError::Public(String::new())), false, |_| {
                CoreError::Unclear
            }),
            Err(CoreError::Unclear)
        );
        assert_eq!(
            contact_outcome(Ok(ContactWrite::Adopted), false, |_| panic!("credit watch")),
            Ok(ContactWrite::Adopted)
        );
    }

    #[test]
    fn private_contact_dispatch_rejects_both_route_changes_before_payment() {
        use ContactsChannel::{Private, Public};
        let peer = Identifier::from([1; 32]);
        let id = b58(&peer);
        let mut sends = 0;
        for (shown, current) in [(Private, Public), (Public, Private)] {
            let add = ContactAction::Add("carol".into());
            let terms = ContactTerms::new("me", &id, shown, None);
            let answer = ContactAction::Accept {
                peer,
                handle: "@carol".into(),
                private: current == Private,
            };
            let reply = ContactTerms::new("me", &id, Private, Some(shown == Private));
            for check in [
                add.reviewed_payment(&terms, "me", current),
                add.reviewed_payment(&terms, "other", shown),
                answer.reviewed_payment(&reply, "me", Private),
                answer.reviewed_payment(&reply, "other", Private),
            ] {
                assert_eq!(check.map(|_| sends += 1), Err(PrivateContactError::Changed));
            }
            assert_eq!(
                add.reviewed_payment(&terms, "me", shown),
                Ok(shown == Private)
            );
        }
        assert_eq!(sends, 0);
    }

    #[test]
    fn private_contact_payment_is_selected_by_protocol_and_incoming_direction() {
        use ContactsChannel::{Private, Public, Unknown};
        let add = ContactAction::Add(String::new());
        assert_eq!(
            add.private_payment(Unknown),
            Err(PrivateContactError::Network)
        );
        assert_eq!(add.private_payment(Public), Ok(false));
        assert_eq!(add.private_payment(Private), Ok(true));
        for private in [true, false] {
            let accept = ContactAction::Accept {
                peer: Identifier::from([1; 32]),
                handle: String::new(),
                private,
            };
            assert_eq!(accept.private_payment(Private), Ok(private));
            assert_ne!(accept.private_payment(Public), Ok(true));
        }
    }

    /// A read of the balance that failed is not a lack of credits; Platform's two
    /// refusals for them are.
    #[test]
    fn only_a_refusal_for_credits_says_not_enough() {
        let unavailable =
            "Platform balance unavailable for identity abc; retry against an up-to-date node";
        assert!(matches!(
            dashpay_failure(unavailable.into()),
            CoreError::Failed(_)
        ));
        for refused in [
            "Insufficient identity abc balance 126042000 required 190000000",
            "Current credits balance 1 is not enough to pay 2 fee",
        ] {
            assert!(
                matches!(dashpay_failure(refused.into()), CoreError::NotEnough),
                "{refused}"
            );
        }
    }
}

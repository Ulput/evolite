//! One bounded private-store pass per unlocked wallet. The SDK owns the cursors,
//! reservations and decision to release a pair. This module never retries a write.

use crate::real::*;
use chain::{ContactError, PRIVATE_CONTACT_SYNC_PAGES, PrivateSync};
use platform_wallet::PlatformWallet;
use std::collections::BTreeSet;
use std::sync::Mutex;
use tokio::time::Instant;

const INTERVAL: Duration = Duration::from_secs(15);

#[derive(Default)]
struct Pass {
    connected: Option<WalletId>,
    next: Option<Instant>,
    // Discovery can add identities after binding the coordinator. A pass cannot
    // vouch for a sender it had not seen when it restored the journal.
    recovered: BTreeSet<Identifier>,
    // Candidates only. A journal entry can outlive an identity's reservation.
    restored_pairs: BTreeSet<(Identifier, Identifier)>,
    // An ambiguous write needs a pass started after its result. Do not infer
    // release just because a peer is absent from the current contact list.
    recheck: BTreeSet<(Identifier, Identifier)>,
    scanned: BTreeSet<(Identifier, Identifier)>,
    failure: Option<PrivateContactError>,
    history_changed: bool,
}

#[derive(Clone, Default)]
pub(in crate::real) struct ContactSync {
    pass: Arc<Mutex<Pass>>,
    busy: busy::BusyFlag,
}

impl ContactSync {
    fn state(&self) -> std::sync::MutexGuard<'_, Pass> {
        self.pass.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(in crate::real) fn connected(&self, id: WalletId) {
        *self.state() = Pass {
            connected: Some(id),
            ..Default::default()
        };
    }

    /// The coordinator can stay bound across a lock. A cancelled task can
    /// only publish to its old session, never to the new one.
    pub(super) fn after_lock(&self, pool_cut: bool) -> Self {
        let session = Self::default();
        if !pool_cut {
            session.state().connected = self.state().connected;
        }
        session
    }

    pub(super) fn start(&self, id: WalletId, channel: ContactsChannel) -> Option<Scan> {
        let mut pass = self.state();
        if channel != ContactsChannel::Private
            || pass.connected != Some(id)
            || pass.next.is_some_and(|at| Instant::now() < at)
        {
            return None;
        }
        let guard = self.busy.take()?;
        pass.next = Some(Instant::now() + INTERVAL);
        Some(Scan {
            sync: self.clone(),
            _guard: guard,
        })
    }

    pub(super) fn recheck(&self, owner: Identifier, peer: Identifier) {
        let mut pass = self.state();
        pass.scanned.remove(&(owner, peer));
        pass.recheck.insert((owner, peer));
    }

    pub(super) fn reread_history(&self) {
        self.state().history_changed = true;
    }

    fn finish(&self, result: Result<PrivateSync, ContactError>) {
        let mut pass = self.state();
        pass.failure = match result {
            Ok(report) => {
                pass.history_changed |= report.requests > 0;
                (report.unpersisted > 0).then_some(PrivateContactError::Persistence)
            }
            Err(ContactError::Private(error)) => Some(error),
            Err(ContactError::Public(_)) => Some(PrivateContactError::Network),
        };
    }

    /// The SDK's readiness alone cannot say whether the host has opened
    /// pre-journal payments, or whether the last cursor update reached disk.
    pub(super) fn apply(&self, me: &Identifier, ready: &mut PrivateContacts) {
        if ready.channel == ContactsChannel::Private {
            let pass = self.state();
            ready.restored &= pass.recovered.contains(me);
            ready.restore_failed |= pass.failure == Some(PrivateContactError::RestoreFailed);
            ready.failure = pass.failure.or(ready.failure);
        }
    }

    async fn read(
        &self,
        chain: &Chain,
        wallet: &PlatformWallet,
        keys: &key_wallet::Wallet,
    ) -> Result<PrivateSync, ContactError> {
        if !chain.private_contacts_supported().await {
            return Err(PrivateContactError::Unsupported.into());
        }
        let owners: BTreeSet<_> = wallet
            .state()
            .await
            .identity_manager
            .managed_identities()
            .filter(|m| m.wallet_id == Some(wallet.wallet_id()) && m.identity_index.is_some())
            .map(|m| m.identity.id())
            .collect();
        self.scan_after_recovery(
            owners,
            wallet.private_payments_held().await,
            chain.restore_private_payments(wallet),
            chain.restore_pending_private_contact_requests(wallet, keys),
            chain.sync_private_contacts(wallet, keys, PRIVATE_CONTACT_SYNC_PAGES),
        )
        .await
    }

    /// The futures are lazy. A failed restoration must not poll the scan, and
    /// the next pass must retry the restoration from the beginning.
    async fn scan_after_recovery(
        &self,
        owners: BTreeSet<Identifier>,
        held: bool,
        journal: impl Future<Output = Result<Vec<(Identifier, Identifier)>, ContactError>>,
        pending: impl Future<Output = Result<Vec<(Identifier, Identifier)>, ContactError>>,
        scan: impl Future<Output = Result<PrivateSync, ContactError>>,
    ) -> Result<PrivateSync, ContactError> {
        if owners.is_empty() {
            self.state().recovered.clear();
            return Ok(PrivateSync::default());
        }
        let checking: Vec<_> = self
            .state()
            .recheck
            .iter()
            .copied()
            .filter(|(owner, _)| owners.contains(owner))
            .collect();
        if held || self.state().recovered != owners {
            self.state().recovered.clear();
            let pairs = journal.await?;
            let older = pending.await?;
            let mut pass = self.state();
            pass.restored_pairs = pairs.into_iter().chain(older).collect();
            pass.recovered = owners;
        }
        let report = scan.await?;
        if report.complete && report.unpersisted == 0 {
            let mut pass = self.state();
            for pair in checking {
                pass.recheck.remove(&pair);
                pass.scanned.insert(pair);
            }
        }
        Ok(report)
    }
}

/// Account builds and the periodic reader share one pass. Neither can
/// move the cursor ahead of restoration or start a second background read.
pub(super) struct Scan {
    sync: ContactSync,
    _guard: busy::BusyGuard,
}

impl Scan {
    pub(super) async fn run(
        self,
        chain: &Chain,
        wallet: Option<&PlatformWallet>,
        keys: &key_wallet::Wallet,
    ) {
        let result = match wallet {
            Some(wallet) => self.sync.read(chain, wallet, keys).await,
            None => Err(PrivateContactError::Network.into()),
        };
        self.sync.finish(result);
    }
}

impl Real {
    pub(in crate::real) fn sync_private_contacts(&mut self) {
        let Some(open) = self.unlocked.as_ref() else {
            return;
        };
        let id = open.id;
        let Some(keys) = open.keys.as_ref() else {
            return;
        };
        if std::mem::take(&mut self.private_sync.state().history_changed) {
            self.history_next = None;
            self.contact_accounts_for.store(0, Ordering::Relaxed);
        }
        let Some(scan) = self.private_sync.start(id, self.contact_channel) else {
            return;
        };
        let keys = keys.clone();
        let chain = self.chain.clone();
        let refresh = self.refresher();
        let work = self.work(PlatformWork::Contacts);
        let task = tokio::spawn(async move {
            let wallet = chain.wallet(&id).await;
            scan.run(&chain, wallet.as_deref(), &keys).await;
            drop(work);
            // Even an empty pass can clear a hold or finish reading the store.
            refresh();
        });
        self.keyed_tasks
            .add(super::keyed::PRIVATE_CONTACTS, task.abort_handle());
    }

    pub(in crate::real) async fn contact_readiness(&self) -> PrivateContacts {
        let Some(open) = self.unlocked.as_ref() else {
            return PrivateContacts::default();
        };
        let Some(me) = self.shown_now(open.id) else {
            return PrivateContacts {
                channel: self
                    .chain
                    .contacts_channel()
                    .await
                    .unwrap_or(ContactsChannel::Unknown),
                keys_missing: true,
                ..Default::default()
            };
        };
        let Some(wallet) = self.chain.wallet(&open.id).await else {
            return PrivateContacts::default();
        };
        let mut ready = self.chain.private_contact_readiness(&wallet, &me).await;
        self.private_sync.apply(&me, &mut ready);
        if ready.channel == ContactsChannel::Private && ready.supported {
            // Collect peers under the read lock, then drop it. Checking a pair
            // can release a discharged payment and take a wallet write lock.
            let mut candidates: BTreeSet<_> = self
                .private_sync
                .state()
                .restored_pairs
                .iter()
                .filter_map(|(sender, peer)| (*sender == me).then_some(*peer))
                .collect();
            let checked = self.private_sync.state().scanned.clone();
            candidates.extend(
                checked
                    .iter()
                    .filter_map(|(sender, peer)| (*sender == me).then_some(*peer)),
            );
            {
                let state = wallet.state().await;
                if let Some(owner) = state.identity_manager.managed_identity(&me) {
                    let requests = owner.dashpay();
                    candidates.extend(requests.contact_request_in_flight());
                    if ready.unresolved {
                        candidates.extend(requests.incoming_contact_requests().keys().copied());
                        candidates.extend(requests.sent_contact_requests().keys().copied());
                    }
                }
            }
            let mut released = Vec::new();
            for peer in candidates {
                match self.chain.private_pair_held(&wallet, &me, &peer).await {
                    Ok(true) => ready.held.push(dashpay::base58(&peer)),
                    Ok(false) => {
                        let mut pass = self.private_sync.state();
                        pass.restored_pairs.remove(&(me, peer));
                        if checked.contains(&(me, peer)) {
                            released.push(peer);
                        }
                    }
                    Err(ContactError::Private(error)) => ready.failure = Some(error),
                    Err(ContactError::Public(_)) => {
                        ready.failure = Some(PrivateContactError::Network)
                    }
                }
            }
            if ready.check("", false).is_ok() {
                let mut pass = self.private_sync.state();
                for peer in released {
                    if pass.scanned.remove(&(me, peer)) {
                        ready.released.push(dashpay::base58(&peer));
                    }
                }
            }
        }
        ready
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn private_contacts_only_scan_the_bound_wallet_and_never_overlap() {
        let session = ContactSync::default();
        let id = [1; 32];
        let private = ContactsChannel::Private;
        assert!(session.start(id, private).is_none());
        session.connected(id);
        assert!(session.start([2; 32], private).is_none());
        assert!(session.start(id, ContactsChannel::Public).is_none());
        assert!(session.start(id, ContactsChannel::Unknown).is_none());
        let running = session.start(id, private).unwrap();
        tokio::time::advance(INTERVAL).await;
        assert!(session.start(id, private).is_none());
        drop(running);
        assert!(session.start(id, private).is_some());
        assert!(session.start(id, private).is_none());
        assert!(session.after_lock(true).start(id, private).is_none());
        let reopened = session.after_lock(false);
        session.finish(Err(PrivateContactError::RestoreFailed.into()));
        assert!(reopened.state().failure.is_none());
        assert!(reopened.start(id, private).is_some());
    }

    #[tokio::test]
    async fn private_contacts_recheck_requires_a_later_successful_scan() {
        let session = ContactSync::default();
        let owner = Identifier::from([1; 32]);
        let peer = Identifier::from([2; 32]);
        let pass = async |result| {
            session
                .scan_after_recovery(
                    [owner].into(),
                    false,
                    async { Ok(Vec::new()) },
                    async { Ok(Vec::new()) },
                    async { result },
                )
                .await
        };
        session.recheck(owner, peer);
        assert!(
            pass(Err(ContactError::Private(PrivateContactError::Scan)))
                .await
                .is_err()
        );
        assert!(session.state().scanned.is_empty());
        pass(Ok(PrivateSync::default())).await.unwrap();
        assert!(session.state().scanned.is_empty());
        pass(Ok(PrivateSync {
            complete: true,
            unpersisted: 1,
            ..Default::default()
        }))
        .await
        .unwrap();
        assert!(session.state().scanned.is_empty());
        pass(Ok(PrivateSync {
            complete: true,
            ..Default::default()
        }))
        .await
        .unwrap();
        assert!(session.state().scanned.contains(&(owner, peer)));
        session.recheck(owner, peer);
        assert!(session.state().scanned.is_empty());
    }

    #[tokio::test]
    async fn private_contacts_restore_before_scanning_and_repeat_after_rediscovery() {
        use std::cell::RefCell;
        let session = ContactSync::default();
        let first = Identifier::from([1; 32]);
        let second = Identifier::from([2; 32]);
        let calls = RefCell::new(Vec::new());
        let run = async |owners, held, fail: Option<&'static str>| {
            let step = |name: &'static str| {
                calls.borrow_mut().push(name);
                if fail == Some(name) {
                    Err(ContactError::Private(PrivateContactError::RestoreFailed))
                } else {
                    Ok(())
                }
            };
            session
                .scan_after_recovery(
                    owners,
                    held,
                    async {
                        step("journal")?;
                        Ok(vec![(first, second)])
                    },
                    async {
                        step("pending")?;
                        Ok(Vec::new())
                    },
                    async {
                        step("scan")?;
                        Ok(PrivateSync::default())
                    },
                )
                .await
        };
        assert!(run(BTreeSet::new(), false, None).await.is_ok());
        assert!(calls.borrow().is_empty());
        for fail in ["journal", "pending"] {
            assert!(run([first].into(), false, Some(fail)).await.is_err());
            assert!(session.state().recovered.is_empty());
            let order = calls.take();
            assert_eq!(order.first(), Some(&"journal"));
            assert_eq!(order.last(), Some(&fail));
            assert!(!order.contains(&"scan"));
        }
        for (owners, held, restore) in [
            ([first].into(), false, true),
            ([first].into(), false, false),
            ([first, second].into(), false, true),
            ([first, second].into(), true, true),
        ] {
            assert!(run(owners, held, None).await.is_ok());
            assert!(session.state().restored_pairs.contains(&(first, second)));
            let order = calls.take();
            if restore {
                assert_eq!(order, ["journal", "pending", "scan"]);
            } else {
                assert_eq!(order, ["scan"]);
            }
        }
    }

    #[test]
    fn private_contacts_host_recovery_and_failed_persistence_block_both_replies() {
        let session = ContactSync::default();
        let me = Identifier::from([1; 32]);
        let check = || {
            let mut ready = PrivateContacts {
                channel: ContactsChannel::Private,
                supported: true,
                pool_ready: true,
                restored: true,
                store_read: true,
                funded: true,
                ..Default::default()
            };
            session.apply(&me, &mut ready);
            (ready.check("peer", false), ready.check("peer", true))
        };
        for error in [
            PrivateContactError::NotRestored,
            PrivateContactError::RestoreFailed,
            PrivateContactError::Persistence,
        ] {
            match error {
                PrivateContactError::RestoreFailed => session.finish(Err(error.into())),
                PrivateContactError::Persistence => {
                    session.state().recovered.insert(me);
                    session.finish(Ok(PrivateSync {
                        unpersisted: 1,
                        ..Default::default()
                    }));
                }
                _ => {}
            }
            assert_eq!(check(), (Err(error), Err(error)));
        }
        session.finish(Ok(PrivateSync {
            complete: true,
            requests: 1,
            ..Default::default()
        }));
        assert_eq!(check(), (Ok(()), Ok(())));
        assert!(session.state().history_changed);
        let mut discovered = PrivateContacts {
            channel: ContactsChannel::Private,
            restored: true,
            ..Default::default()
        };
        session.apply(&Identifier::from([2; 32]), &mut discovered);
        assert!(!discovered.restored);
        assert!(session.after_lock(false).state().recovered.is_empty());
        session.connected([4; 32]);
        assert_eq!(
            check(),
            (
                Err(PrivateContactError::NotRestored),
                Err(PrivateContactError::NotRestored)
            )
        );
    }
}

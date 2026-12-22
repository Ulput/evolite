//! Giving up one of the shown identity's DPNS names — free it or close it for good —
//! on a network proved at Platform protocol 15 ([`evolite_api::features::active`]).

use crate::real::*;
use evolite_api::GiveUpChoices;
use evolite_api::features::{Feature, PROTOCOL_15, active};

/// Said when the network is not proved at protocol 15 (yet): by the gate, or by the SDK's own
/// refusal. Nothing was sent.
pub(in crate::real) fn network_not_ready(needs: u32) -> CoreError {
    CoreError::NetworkNotReady { needs }
}

/// Said when «Close for good» comes without its second confirmation (the customer, 2026-12-02).
pub(in crate::real) fn close_not_confirmed() -> CoreError {
    CoreError::NotAvailable(
        tr!("Closing a name for good takes its second confirmation: nothing was sent").into(),
    )
}

/// Said while an earlier give-up of the name may still land.
pub(in crate::real) fn give_up_on_its_way() -> CoreError {
    CoreError::NotAvailable(
        tr!("The earlier giving up of this name may still go through: wait two minutes, then look at the name again").into(),
    )
}

/// Whether `watch` is a give-up of `label`.
pub(in crate::real) fn gives_up(watch: &sent::Watch, label: &str) -> bool {
    matches!(watch, sent::Watch::NameGone { label: l, .. } if l.eq_ignore_ascii_case(label))
}

fn give_up_pending(unclear: &sent::Unclear, acting: &str, label: &str) -> bool {
    unclear.waits(acting, |watch| gives_up(watch, label))
}

/// after `label` goes, the name that becomes the main one (when it was the main one and
/// another is left), and whether none is left. `names`: the identity's, the main one first.
pub(in crate::real) fn after_give_up(names: &[String], label: &str) -> (Option<String>, bool) {
    let left: Vec<&String> = names
        .iter()
        .filter(|n| !n.eq_ignore_ascii_case(label))
        .collect();
    let was_main = names.first().is_some_and(|n| n.eq_ignore_ascii_case(label));
    let next = if was_main {
        left.first().map(|n| (*n).clone())
    } else {
        None
    };
    (next, left.is_empty())
}

/// The key of a give-up line «in transit» of `label` by `acting`; completed lines carry no key,
/// so a later give-up of the same name never replaces an earlier one.
fn line_key(acting: &str, label: &str) -> String {
    format!("give-up-in-transit:{acting}:{}", label.to_lowercase())
}

/// The give-up line of `label` by `acting` that is still «in transit», if any.
fn in_transit_entry(
    journal: &journal::Journal,
    acting: &str,
    label: &str,
) -> Option<journal::Entry> {
    journal.entries().into_iter().find(|e| {
        matches!(
            &e.kind,
            Some(journal::Kind::NameGivenUp { label: l, sending: true, .. })
                if l.eq_ignore_ascii_case(label)
        ) && e.identity.as_deref() == Some(acting)
    })
}

/// When the pending intent was reserved, independent of the SDK's return.
#[cfg(test)]
fn in_transit(journal: &journal::Journal, acting: &str, label: &str) -> Option<Timestamp> {
    in_transit_entry(journal, acting, label).map(|e| e.at)
}

/// Keep the attempt key across the network await. A stale read must never
/// settle a later attempt for the same name.
struct Attempt {
    key: String,
    acting: String,
    label: String,
    close: bool,
    document: Option<String>,
    read_started: std::time::Instant,
}

impl Attempt {
    fn from_entry(entry: journal::Entry) -> Option<Self> {
        let journal::Kind::NameGivenUp {
            label,
            closed,
            document_id,
            sending: true,
            ..
        } = entry.kind?
        else {
            return None;
        };
        Some(Self {
            key: entry.key?,
            acting: entry.identity?,
            label,
            close: closed,
            document: document_id,
            read_started: std::time::Instant::now(),
        })
    }

    fn watches(&self, watch: &sent::Watch) -> bool {
        matches!(watch, sent::Watch::NameGone { key, .. } if key == &self.key)
    }

    /// Called only inside the journal's per-wallet reconciliation lock.
    fn restore(&self, unclear: &sent::Unclear, ended_at: Option<Timestamp>) {
        if unclear.waits(&self.acting, |watch| self.watches(watch)) {
            return;
        }
        // History timestamps have whole-second precision. Discount a partial
        // second. An interrupted write or a clock behind the end starts at zero.
        let age = ended_at
            .and_then(|end| u64::try_from(now().saturating_sub(end)).ok())
            .map_or(0, |secs| secs.saturating_sub(1));
        unclear.restore(
            give_up_hold(&self.acting, &self.label, &self.key),
            Duration::from_secs(age),
        );
    }
}

/// Both the dialog and the poll use the same durable transition. An old answer
/// cannot release a newer hold, even when both attempts used the same document.
fn settle_one(
    unclear: &sent::Unclear,
    journal: &journal::Journal,
    requests: &name_requests::NameRequests,
    attempt: &Attempt,
    name: chain::NameNow,
) -> bool {
    use chain::NameNow;
    use journal::GiveUpResult;
    journal.with_pending_give_up(&attempt.key, |ended_at| {
        attempt.restore(unclear, ended_at);
        let outcome = match (attempt.close, name) {
            (true, NameNow::Tombstoned) | (false, NameNow::Gone) => GiveUpResult::Confirmed(None),
            (false, NameNow::There)
                if unclear.give_up_quiet_at(&attempt.key, attempt.read_started) =>
            {
                GiveUpResult::Refused
            }
            _ => return false,
        };
        if !journal.finish_give_up(&attempt.key, outcome, requests) {
            return false;
        }
        let _ = unclear.take_if(&attempt.acting, |w| attempt.watches(w));
        true
    })
}

/// Each callback owns the same attempt across its await. A future borrowing
/// the loop variable through AsyncFn(&Attempt) cannot prove Send for the poll.
async fn settle_give_ups<Forget, Look>(
    unclear: &sent::Unclear,
    journal: &journal::Journal,
    requests: &name_requests::NameRequests,
    only: Option<&str>,
    mut forget: impl FnMut(Arc<Attempt>) -> Forget + Send,
    mut look: impl FnMut(Arc<Attempt>) -> Look + Send,
) -> bool
where
    Forget: Future<Output = ()> + Send,
    Look: Future<Output = chain::NameNow> + Send,
{
    let mut closed = false;
    for attempt in journal
        .entries()
        .into_iter()
        .filter_map(Attempt::from_entry)
    {
        if only.is_some_and(|o| o != attempt.acting) || journal.give_up_active(&attempt.key) {
            continue;
        }
        let attempt = Arc::new(attempt);
        let name = look(Arc::clone(&attempt)).await;
        if settle_one(unclear, journal, requests, &attempt, name) {
            closed = true;
            if matches!(name, chain::NameNow::Gone | chain::NameNow::Tombstoned) {
                forget(attempt).await;
            }
        }
    }
    closed
}

/// Read the actual domain, never the wallet's cached list of names.
pub(in crate::real) fn settle_sent_give_ups(
    chain: &Chain,
    wallet: &platform_wallet::PlatformWallet,
    unclear: &sent::Unclear,
    journal: &journal::Journal,
    requests: &name_requests::NameRequests,
) -> impl Future<Output = bool> + Send {
    settle_give_ups(
        unclear,
        journal,
        requests,
        None,
        move |attempt| async move {
            if let Ok(me) = Identifier::from_string(&attempt.acting, Encoding::Base58) {
                chain.forget_name(wallet, &me, &attempt.label).await;
            }
        },
        move |attempt| async move {
            let Ok(me) = Identifier::from_string(&attempt.acting, Encoding::Base58) else {
                return chain::NameNow::Unknown;
            };
            let read = chain.give_up_choices(wallet, &me, &attempt.label).await;
            chain
                .name_now(
                    &attempt.label,
                    attempt.document.as_deref(),
                    attempt.close,
                    &read,
                )
                .await
        },
    )
}

fn give_up_hold(acting: &str, label: &str, key: &str) -> sent::Pending {
    sent::Pending::new(
        acting.to_owned(),
        sent::Watch::NameGone {
            label: label.to_owned(),
            key: key.to_owned(),
        },
        None,
        None,
        Some(acting.to_owned()),
    )
}

/// Recheck the journal key under the same lock as the poll and the dialog.
pub(in crate::real) fn restore_give_up(
    unclear: &sent::Unclear,
    journal: &journal::Journal,
    acting: &str,
    label: &str,
) {
    if let Some(attempt) = in_transit_entry(journal, acting, label).and_then(Attempt::from_entry) {
        journal.with_pending_give_up(&attempt.key, |ended_at| {
            attempt.restore(unclear, ended_at);
            true
        });
    }
}

/// The SDK is called only after the recovery record reached disk. Cancellation
/// at either await point leaves that exact attempt available to the names poll.
async fn send_reserved(
    journal: &journal::Journal,
    requests: &name_requests::NameRequests,
    unclear: &sent::Unclear,
    acting: &str,
    target: chain::GiveUpTarget<'_>,
    send: impl AsyncFnOnce() -> Result<Option<Duffs>, chain::GiveUpError>,
) -> Result<(), CoreError> {
    let mut nonce = [0; 16];
    getrandom::fill(&mut nonce).map_err(|_| held::write_refused())?;
    let mut entry = line(acting, target.label, target.close, true, None);
    entry.key = Some(format!("give-up:{:032x}", u128::from_le_bytes(nonce)));
    if let Some(journal::Kind::NameGivenUp { document_id, .. }) = &mut entry.kind {
        *document_id = Some(target.document_id.to_owned());
    }
    let flight = journal
        .begin_give_up(entry)
        .map_err(|_| held::write_refused())?
        .ok_or_else(give_up_on_its_way)?;
    let result = send().await;
    let ended_at = now();
    let outcome = match &result {
        Ok(cost) => Some(journal::GiveUpResult::Confirmed(*cost)),
        Err(chain::GiveUpError::Unconfirmed(_)) => None,
        Err(_) => Some(journal::GiveUpResult::Refused),
    };
    if let Some(outcome) = outcome
        && journal.finish_give_up(&flight.key, outcome, requests)
    {
        return result.map(|_| ()).map_err(give_up_error);
    }
    // The flight excludes readers until the live hold exists. If dating the
    // durable intent fails, its absent end forces a full quiet on recovery.
    let _ = flight.record_end(ended_at);
    Err(unclear.not_seen(give_up_hold(acting, target.label, &flight.key)))
}

/// What a give-up changed in the identity's credits, in duffs, and whether both reads were
/// known. A signed difference: freeing a name deletes its document and returns part of its
/// storage fee, so the credits may go up (a negative `spent`, a positive amount in History);
/// zero is a known result too. Unlike [`write_cost`], no sign is discarded.
pub(in crate::real) fn give_up_cost(before: Option<u64>, after: Option<u64>) -> (Duffs, bool) {
    match (before, after) {
        (Some(before), Some(after)) => (
            identity::credits_as_duffs(before) - identity::credits_as_duffs(after),
            true,
        ),
        _ => (0, false),
    }
}

/// The History line of a give-up: «in transit» (`sending`) or done, with what it took (`None`:
/// not known — History shows a dash, never 0).
fn line(
    acting: &str,
    label: &str,
    closed: bool,
    sending: bool,
    spent: Option<Duffs>,
) -> journal::Entry {
    let kind = journal::Kind::NameGivenUp {
        label: label.to_owned(),
        closed,
        document_id: None,
        ended_at: None,
        sending,
    };
    // default-ok: an unknown cost is marked so on the next line and shown as a dash
    let took = spent.unwrap_or(0);
    let mut entry = journal::entry_of(kind, now(), took, Some(acting.to_owned()));
    entry.key = sending.then(|| line_key(acting, label));
    entry.cost_known = spent.is_some();
    entry
}

/// Whether the network is proved at protocol 15: [`Feature::NameGiveUp`] on.
async fn gate(chain: &Chain) -> Result<(), CoreError> {
    let network = crate::network::current();
    let known = chain.proven_protocol().await;
    // Not proved yet this run: one look, as the snapshot's round would.
    let known = match known {
        Some(_) => known,
        None => chain.look_for_protocol(PROTOCOL_15).await,
    };
    if active(Feature::NameGiveUp, network, known) {
        Ok(())
    } else {
        Err(network_not_ready(PROTOCOL_15))
    }
}

/// A give-up's failure, as the core says it; an unconfirmed one is kept by the caller.
fn give_up_error(e: chain::GiveUpError) -> CoreError {
    match e {
        chain::GiveUpError::NotAtProtocol { needs } => network_not_ready(needs),
        chain::GiveUpError::NoSuchName => CoreError::NameNotFound,
        chain::GiveUpError::Unconfirmed(_) => CoreError::Unclear,
        chain::GiveUpError::Failed(text) => platform_failure(text),
    }
}

impl Real {
    /// What the network accepts for giving up the shown identity's `label`, in the
    /// background: [`Event::GiveUpChoices`]. A name found gone settles an earlier give-up of it.
    pub(in crate::real) fn give_up_choices(
        &self,
        ask: u64,
        label: String,
    ) -> Result<(), CoreError> {
        let (id, _) = self.dashpay_ready()?;
        let chain = self.chain.clone();
        let unclear = self.unclear.clone();
        let journal = self.journal.clone();
        let requests = self.name_requests.clone();
        let refresh = self.refresher();
        let pinned = self.shown_now(id);
        self.answer_later("task:give_up_choices", async move {
            let result = async {
                gate(&chain).await?;
                let wallet = chain
                    .wallet(&id)
                    .await
                    .ok_or(CoreError::Failed(NOT_LOADED.into()))?;
                let (acting, me) =
                    pinned_acting(&wallet, pinned)
                        .await
                        .ok_or(CoreError::NotAvailable(
                            tr!("The wallet has no identity").into(),
                        ))?;
                let pending =
                    in_transit_entry(&journal, &acting, &label).and_then(Attempt::from_entry);
                if pending
                    .as_ref()
                    .is_some_and(|p| journal.give_up_active(&p.key))
                {
                    return Err(give_up_on_its_way());
                }
                let read = chain.give_up_choices(&wallet, &me, &label).await;
                if let Some(attempt) = pending {
                    let evidence = chain
                        .name_now(&label, attempt.document.as_deref(), attempt.close, &read)
                        .await;
                    if !settle_one(&unclear, &journal, &requests, &attempt, evidence) {
                        return Err(give_up_on_its_way());
                    }
                    refresh();
                }
                match read {
                    Ok(choices) => {
                        let names = chain.names_of(&wallet, &me).await;
                        let (next_primary, last_name) = after_give_up(&names, &label);
                        Ok(GiveUpChoices {
                            document_id: choices.document_id,
                            can_free: choices.can_free,
                            can_close: choices.can_close,
                            next_primary,
                            last_name,
                            fee: None,
                        })
                    }
                    Err(chain::GiveUpError::NoSuchName) => {
                        chain.forget_name(&wallet, &me, &label).await;
                        // The names' list is drawn again without it.
                        refresh();
                        Err(CoreError::NameNotFound)
                    }
                    Err(e) => Err(give_up_error(e)),
                }
            }
            .await;
            Event::GiveUpChoices { ask, label, result }
        });
        Ok(())
    }

    /// Gives up the shown identity's `label` in the background — `close`: for good —
    /// if it is still `document_id`. «Close for good» without `close_confirmed` sends nothing.
    /// An outcome not known is kept ([`sent::Watch::NameGone`]): no other give-up of the name
    /// goes until it settles. `Done { what: DoneWhat::Name }`.
    pub(in crate::real) async fn give_up_name(
        &self,
        label: String,
        document_id: String,
        close: bool,
        close_confirmed: bool,
    ) -> Result<(), CoreError> {
        if close && !close_confirmed {
            return Err(close_not_confirmed());
        }
        let (id, keys) = self.dashpay_ready()?;
        let needed = self.fees_now(0).await.document_write;
        let Some(busy) = self.identity_busy.take() else {
            return Err(super::identity_keys::identity_busy());
        };
        let chain = self.chain.clone();
        let refresh = self.refresher();
        let unclear = self.unclear.clone();
        let requests = self.name_requests.clone();
        let journal = self.journal.clone();
        let pinned = self.shown_now(id);
        self.answer_later("task:give_up_name", async move {
            let result = async {
                gate(&chain).await?;
                let wallet = chain
                    .wallet(&id)
                    .await
                    .ok_or(CoreError::Failed(NOT_LOADED.into()))?;
                let (acting, me) =
                    pinned_acting(&wallet, pinned)
                        .await
                        .ok_or(CoreError::NotAvailable(
                            tr!("The wallet has no identity").into(),
                        ))?;
                restore_give_up(&unclear, &journal, &acting, &label);
                // Elapsed time alone is not evidence that the earlier write failed.
                if give_up_pending(&unclear, &acting, &label) {
                    return Err(give_up_on_its_way());
                }
                let before = chain.identity_credits(&wallet, &me, false).await;
                let target = chain::GiveUpTarget {
                    label: &label,
                    document_id: &document_id,
                    close,
                };
                send_reserved(&journal, &requests, &unclear, &acting, target, async || {
                    chain
                        .give_up_name(&wallet, &keys, &me, target, needed)
                        .await?;
                    if close {
                        let read = chain.give_up_choices(&wallet, &me, &label).await;
                        if chain
                            .name_now(&label, Some(&document_id), true, &read)
                            .await
                            != chain::NameNow::Tombstoned
                        {
                            return Err(chain::GiveUpError::Unconfirmed(
                                "closure not proved".into(),
                            ));
                        }
                    }
                    let after = chain.identity_credits(&wallet, &me, true).await;
                    let (spent, known) = give_up_cost(before, after);
                    Ok(known.then_some(spent))
                })
                .await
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
}

#[cfg(test)]
mod tests {
    use super::*;

    /// the main name given up hands «main» to the next; another name leaves it; the only
    /// name leaves none.
    #[test]
    fn the_next_main_name_is_the_one_after() {
        let names = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            after_give_up(&names(&["alice", "bob"]), "Alice"),
            (Some("bob".into()), false)
        );
        assert_eq!(
            after_give_up(&names(&["alice", "bob"]), "bob"),
            (None, false)
        );
        assert_eq!(after_give_up(&names(&["alice"]), "alice"), (None, true));
    }

    /// The SDK's refusal below 15 is «the network has not moved yet», an
    /// unconfirmed result is «not known», a name not there is «no such name».
    #[test]
    fn a_give_ups_failure_reads_as_the_core_says_it() {
        assert_eq!(
            give_up_error(chain::GiveUpError::NotAtProtocol { needs: 15 }),
            network_not_ready(15)
        );
        assert_eq!(
            give_up_error(chain::GiveUpError::Unconfirmed("x".into())),
            CoreError::Unclear
        );
        assert_eq!(
            give_up_error(chain::GiveUpError::NoSuchName),
            CoreError::NameNotFound
        );
    }

    /// The architect's r1 Must: an unclear give-up is kept on the disk. After a restart (a new,
    /// empty hold) its History line «in transit» brings the hold back from the time it was sent:
    /// sent a minute ago, another give-up of the name waits; once a read shows the name gone the
    /// line is settled, no longer in transit. Mutant: nothing restored → red.
    #[test]
    fn an_unclear_give_up_holds_after_a_restart() {
        let (kept, journal) = Kept::new("give-up");
        sent_ago(&journal, ("me", "alice"), 60);
        // The restart: the journal read again, nothing held in memory.
        let journal = journal::Journal::new(kept.0.join("platform-history.json"));
        let unclear = sent::Unclear::default();
        restore_give_up(&unclear, &journal, "me", "Alice");
        assert!(unclear.on_their_way("me", |p| gives_up(&p.watch, "alice")));
        assert!(!unclear.on_their_way("me", |p| gives_up(&p.watch, "bob")));
        // Gone, as a read shows it: the line is settled.
        assert!(settle_read(
            &unclear,
            &journal,
            &kept.requests(),
            ("me", "alice"),
            chain::NameNow::Gone
        ));
        assert_eq!(in_transit(&journal, "me", "alice"), None);
        assert_eq!(journal.entries().len(), 1, "the line stays, done");
    }

    /// A give-up whose cost could not be read says so (History shows a dash, not 0); a
    /// read one keeps what it took. Mutant: the cost always known → red.
    #[test]
    fn a_give_up_of_unknown_cost_is_marked_so() {
        assert!(!line("me", "alice", false, false, None).cost_known);
        let known = line("me", "alice", false, false, Some(20_000));
        assert!(known.cost_known);
        assert_eq!(known.spent, 20_000);
    }

    /// A completed give-up carries no key and a new one of the same name is appended, not
    /// written over it (the r4 Must 2). An earlier build's completed line keeps its old key and
    /// is left alone when the new line settles. Mutant: every line keyed by name → red.
    #[test]
    fn a_later_give_up_never_replaces_a_completed_line() {
        let (_kept, journal) = Kept::new("give-up-history");
        let done_first = line("me", "alice", false, false, Some(20_000));
        assert_eq!(done_first.key, None, "a completed line has no key");
        journal.put(done_first);
        let mut sent_line = line("me", "alice", true, true, None);
        assert_eq!(
            sent_line.key.as_deref(),
            Some("give-up-in-transit:me:alice")
        );
        sent_line.at = now() - 10;
        journal.put(sent_line);
        let lines: Vec<_> = journal
            .entries()
            .into_iter()
            .filter(|e| matches!(e.kind, Some(journal::Kind::NameGivenUp { .. })))
            .collect();
        assert_eq!(lines.len(), 2, "both give-ups kept in History");

        // An older build's completed line, keyed `give-up:me:alice`, is not touched either.
        let (legacy_folder, legacy) = Kept::new("give-up-legacy");
        let mut old_done = line("me", "alice", false, false, Some(20_000));
        old_done.key = Some("give-up:me:alice".into());
        legacy.put(old_done);
        let mut new_sent = line("me", "alice", false, true, None);
        new_sent.at = now() - 100_000;
        legacy.put(new_sent);
        assert!(
            settle_read(
                &sent::Unclear::default(),
                &legacy,
                &legacy_folder.requests(),
                ("me", "alice"),
                chain::NameNow::Gone
            ),
            "the in-transit line is closed"
        );
        let kept = legacy.entries();
        assert_eq!(kept.len(), 2, "the old completed line stays");
        assert!(
            kept.iter()
                .any(|e| e.key.as_deref() == Some("give-up:me:alice"))
        );
        assert!(done(&legacy, "me", "alice"));
        assert!(
            !settle_read(
                &sent::Unclear::default(),
                &legacy,
                &legacy_folder.requests(),
                ("me", "alice"),
                chain::NameNow::There
            ),
            "nothing left in transit to close"
        );
        assert_eq!(
            legacy.entries().len(),
            2,
            "a completed line is never removed"
        );
    }

    /// Opening the give-up window on a name whose earlier give-up is already completed: the
    /// `Ok` choices branch (settled with `There`) and the `NoSuchName` branch (settled with
    /// `Gone`) both leave the completed line as it is and close nothing (the r4 Must 2).
    #[test]
    fn opening_the_window_keeps_an_earlier_completed_line() {
        let (folder, journal) = Kept::new("give-up-reopen");
        journal.put(line("me", "alice", false, false, Some(20_000)));
        let unclear = sent::Unclear::default();
        assert!(!settle_read(
            &unclear,
            &journal,
            &folder.requests(),
            ("me", "alice"),
            chain::NameNow::There
        ));
        assert_eq!(journal.entries().len(), 1, "Ok choices: the line stays");
        assert!(done(&journal, "me", "alice"));
        assert!(!settle_read(
            &unclear,
            &journal,
            &folder.requests(),
            ("me", "alice"),
            chain::NameNow::Gone
        ));
        assert_eq!(journal.entries().len(), 1, "NoSuchName: the line stays");
        assert!(done(&journal, "me", "alice"));
    }

    /// Still there past the quiet for a name whose earlier give-up was already completed: only
    /// the in-transit line goes (the view is asked to refresh), the completed one stays.
    #[test]
    fn settling_a_failed_retry_keeps_the_completed_line() {
        let (folder, journal) = Kept::new("give-up-retry");
        journal.put(line("me", "alice", false, false, Some(20_000)));
        sent_ago(&journal, ("me", "alice"), 100_000);
        let unclear = sent::Unclear::default();
        assert!(settle_read(
            &unclear,
            &journal,
            &folder.requests(),
            ("me", "alice"),
            chain::NameNow::There
        ));
        let entries = journal.entries();
        assert_eq!(entries.len(), 1, "the completed line stays");
        assert!(done(&journal, "me", "alice"));
        assert_eq!(in_transit(&journal, "me", "alice"), None);
    }

    /// The cost of a give-up is a signed difference of credits: a refund on freeing a name is
    /// negative spent (History shows it as income), zero is known, a missing read is unknown.
    /// Mutant: `write_cost`'s non-positive sign discarded → red.
    #[test]
    fn the_cost_of_a_give_up_may_be_a_refund_or_zero() {
        let credits = |duffs: i64| (duffs as u64) * 1000;
        assert_eq!(
            give_up_cost(Some(credits(1_000_000)), Some(credits(980_000))),
            (20_000, true)
        );
        assert_eq!(
            give_up_cost(Some(credits(1_000_000)), Some(credits(1_020_000))),
            (-20_000, true)
        );
        assert_eq!(
            give_up_cost(Some(credits(1_000_000)), Some(credits(1_000_000))),
            (0, true)
        );
        assert_eq!(give_up_cost(None, Some(credits(1_000_000))), (0, false));
        assert_eq!(give_up_cost(Some(credits(1_000_000)), None), (0, false));
    }

    /// A journal in a folder of its own, removed when the test ends.
    struct Kept(std::path::PathBuf);
    fn settle_read(
        unclear: &sent::Unclear,
        journal: &journal::Journal,
        requests: &name_requests::NameRequests,
        (acting, label): (&str, &str),
        name: chain::NameNow,
    ) -> bool {
        in_transit_entry(journal, acting, label)
            .and_then(Attempt::from_entry)
            .is_some_and(|a| settle_one(unclear, journal, requests, &a, name))
    }

    impl Kept {
        fn requests(&self) -> name_requests::NameRequests {
            name_requests::NameRequests::new(self.0.join("name-requests.json"))
        }
        fn reopen(&self) -> journal::Journal {
            journal::Journal::new(self.0.join("platform-history.json"))
        }
        fn winner(&self) {
            let mut request = name_requests::NameRequest::new(
                "me",
                "alice",
                &name_requests::ContestSnapshot::default(),
                0,
                now(),
                1,
                1,
            );
            request.result = Some((name_requests::Outcome::Won, now()));
            self.requests().put(request).unwrap();
        }
        fn new(name: &str) -> (Self, journal::Journal) {
            let dir = std::env::temp_dir().join(format!("evolite-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let journal = journal::Journal::new(dir.join("platform-history.json"));
            (Self(dir), journal)
        }
    }
    impl Drop for Kept {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn target(close: bool) -> chain::GiveUpTarget<'static> {
        chain::GiveUpTarget {
            label: "alice",
            document_id: "domain",
            close,
        }
    }

    #[tokio::test]
    async fn a_give_up_cannot_start_if_the_intent_cannot_be_saved() {
        let (kept, journal) = Kept::new("give-up-unwritable");
        assert!(journal.entries().is_empty());
        std::fs::create_dir(kept.0.join("platform-history.json")).unwrap();
        let result = send_reserved(
            &journal,
            &kept.requests(),
            &sent::Unclear::default(),
            "me",
            target(true),
            async || panic!("a failed reservation reached the SDK"),
        )
        .await;
        assert_eq!(result, Err(held::write_refused()));
        assert!(journal.entries().is_empty());
    }

    #[tokio::test]
    async fn interrupted_give_up_is_on_disk_before_broadcast_and_blocks_a_second_send() {
        for broadcast in [false, true] {
            let (kept, journal) = Kept::new("give-up-interrupted");
            let requests = kept.requests();
            let unclear = sent::Unclear::default();
            let sends = std::cell::Cell::new(0);
            let send = async || {
                let durable = kept.reopen();
                let attempt =
                    Attempt::from_entry(in_transit_entry(&durable, "me", "alice").unwrap())
                        .unwrap();
                assert!(attempt.close && journal.give_up_active(&attempt.key));
                assert_eq!(attempt.document.as_deref(), Some("domain"));
                assert!(durable.finished_entries().is_empty());
                assert!(!settle_one(
                    &unclear,
                    &journal,
                    &requests,
                    &attempt,
                    chain::NameNow::Tombstoned
                ));
                if broadcast {
                    sends.set(1);
                }
                std::future::pending::<Result<Option<Duffs>, chain::GiveUpError>>().await
            };
            tokio::select! {
                biased;
                _ = send_reserved(&journal,&requests,&unclear,"me",target(true),send) => panic!("write returned"),
                () = std::future::ready(()) => {}
            }
            drop(journal);
            let reopened = kept.reopen();
            let new_session = sent::Unclear::default();
            restore_give_up(&new_session, &reopened, "me", "alice");
            assert!(give_up_pending(&new_session, "me", "alice"));
            let second = send_reserved(
                &reopened,
                &requests,
                &new_session,
                "me",
                target(false),
                async || {
                    sends.set(sends.get() + 1);
                    Ok(None)
                },
            )
            .await;
            assert_eq!(second, Err(give_up_on_its_way()));
            assert_eq!(sends.get(), i32::from(broadcast));
            assert_eq!(reopened.entries().len(), 1);
        }
    }

    #[tokio::test]
    async fn a_give_up_close_after_restart_needs_the_tombstone_and_retires_the_winner_once() {
        let (kept, journal) = Kept::new("give-up-tombstone");
        kept.winner();
        let sent = send_reserved(
            &journal,
            &kept.requests(),
            &sent::Unclear::default(),
            "me",
            target(true),
            async || Err(chain::GiveUpError::Unconfirmed("timeout".into())),
        )
        .await;
        assert_eq!(sent, Err(CoreError::Unclear));
        drop(journal);
        let journal = kept.reopen();
        let requests = kept.requests();
        let unclear = sent::Unclear::default();
        let attempt =
            Attempt::from_entry(in_transit_entry(&journal, "me", "alice").unwrap()).unwrap();
        for proof in [Some(false), None] {
            assert!(
                !settle_give_ups(
                    &unclear,
                    &journal,
                    &requests,
                    None,
                    |_| std::future::ready(()),
                    |a| async move {
                        chain::name_now_of(
                            &Err(chain::GiveUpError::NoSuchName),
                            a.document.as_deref(),
                            a.close,
                            proof,
                        )
                    }
                )
                .await
            );
            assert!(give_up_pending(&unclear, "me", "alice"));
        }
        for inconsistent in [chain::NameNow::Gone, chain::NameNow::There] {
            assert!(!settle_one(
                &unclear,
                &journal,
                &requests,
                &attempt,
                inconsistent
            ));
        }
        assert_eq!(kept.requests().load().len(), 1);
        assert!(kept.reopen().finished_entries().is_empty());
        assert!(
            settle_give_ups(
                &unclear,
                &journal,
                &requests,
                None,
                |_| std::future::ready(()),
                |a| async move {
                    chain::name_now_of(
                        &Err(chain::GiveUpError::NoSuchName),
                        a.document.as_deref(),
                        a.close,
                        Some(true),
                    )
                }
            )
            .await
        );
        assert!(!settle_one(
            &unclear,
            &journal,
            &requests,
            &attempt,
            chain::NameNow::Tombstoned
        ));
        assert!(!give_up_pending(&unclear, "me", "alice"));
        assert!(kept.requests().load().is_empty());
        let history = kept.reopen().entries();
        assert_eq!(history.len(), 1);
        assert!(matches!(
            history[0].kind,
            Some(journal::Kind::NameGivenUp {
                closed: true,
                sending: false,
                ..
            })
        ));
        assert!(!history[0].cost_known);
    }

    #[tokio::test]
    async fn a_slow_give_up_gets_a_full_quiet_after_unconfirmed_even_on_reopen() {
        let (kept, journal) = Kept::new("give-up-slow");
        let requests = kept.requests();
        let unclear = sent::Unclear::default();
        let sends = std::cell::Cell::new(0);
        let old = now() - 10_000;
        let result = send_reserved(
            &journal,
            &requests,
            &unclear,
            "me",
            target(false),
            async || {
                sends.set(sends.get() + 1);
                // The reservation is already old when the SDK finally returns.
                let mut intent = in_transit_entry(&journal, "me", "alice").unwrap();
                intent.at = old;
                assert!(journal.put(intent));
                Err(chain::GiveUpError::Unconfirmed("timeout".into()))
            },
        )
        .await;
        assert_eq!(result, Err(CoreError::Unclear));
        let mut saved = in_transit_entry(&kept.reopen(), "me", "alice").unwrap();
        assert_eq!(saved.at, old);
        let check = async |journal: &journal::Journal, unclear: &sent::Unclear| {
            let a = Attempt::from_entry(in_transit_entry(journal, "me", "alice").unwrap()).unwrap();
            let there = chain::name_now_of(
                &Ok(chain::GiveUpChoices {
                    document_id: "domain".into(),
                    can_free: true,
                    can_close: true,
                }),
                a.document.as_deref(),
                a.close,
                None,
            );
            assert_eq!(there, chain::NameNow::There);
            assert!(!settle_one(unclear, journal, &requests, &a, there));
            assert!(unclear.on_their_way("me", |p| a.watches(&p.watch)));
            assert_eq!(in_transit(journal, "me", "alice"), Some(old));
            let retry = send_reserved(
                journal,
                &requests,
                unclear,
                "me",
                target(false),
                async || {
                    sends.set(sends.get() + 1);
                    Ok(None)
                },
            )
            .await;
            assert_eq!(retry, Err(give_up_on_its_way()));
            assert_eq!(sends.get(), 1);
        };
        check(&journal, &unclear).await;
        drop(journal);
        let reopened = kept.reopen();
        check(&reopened, &sent::Unclear::default()).await;
        // Move only the known end past QUIET. A fresh matching read now
        // permits a retry.
        let Some(journal::Kind::NameGivenUp { ended_at, .. }) = &mut saved.kind else {
            panic!("give-up")
        };
        assert!(ended_at.is_some_and(|end| end > old));
        *ended_at = Some(old);
        assert!(reopened.put(saved));
        let after = kept.reopen();
        let session = sent::Unclear::default();
        assert!(settle_read(
            &session,
            &after,
            &requests,
            ("me", "alice"),
            chain::NameNow::There
        ));
        assert!(!give_up_pending(&session, "me", "alice"));
        send_reserved(
            &after,
            &requests,
            &session,
            "me",
            target(false),
            async || {
                sends.set(sends.get() + 1);
                Ok(None)
            },
        )
        .await
        .unwrap();
        assert_eq!(sends.get(), 2);
    }

    #[test]
    fn an_interrupted_give_up_with_no_send_end_starts_a_fresh_quiet() {
        let (kept, journal) = Kept::new("give-up-no-end");
        let mut intent = line("me", "alice", false, true, None);
        intent.at = now() - 10_000;
        assert!(journal.put(intent));
        let reopened = kept.reopen();
        let unclear = sent::Unclear::default();
        assert!(!settle_read(
            &unclear,
            &reopened,
            &kept.requests(),
            ("me", "alice"),
            chain::NameNow::There
        ));
        assert!(unclear.on_their_way("me", |p| gives_up(&p.watch, "alice")));
        assert_eq!(kept.reopen().entries().len(), 1);
    }

    #[tokio::test]
    async fn concurrent_give_up_readers_cannot_restore_a_retired_key_or_release_its_successor() {
        let (kept, journal) = Kept::new("give-up-concurrent");
        sent_ago(&journal, ("me", "alice"), 10_000);
        let journal = kept.reopen();
        let requests = kept.requests();
        let unclear = sent::Unclear::default();
        let barrier = std::sync::Barrier::new(2);
        let attempt =
            || Attempt::from_entry(in_transit_entry(&journal, "me", "alice").unwrap()).unwrap();
        let stale = std::thread::scope(|scope| {
            let window = scope.spawn(|| {
                let old = attempt();
                barrier.wait(); // The window read the line but hasn't restored its hold.
                barrier.wait(); // The poll has completed that exact key.
                assert!(!settle_one(
                    &unclear,
                    &journal,
                    &requests,
                    &old,
                    chain::NameNow::There
                ));
                old
            });
            let poll = attempt();
            barrier.wait();
            let settled = settle_one(&unclear, &journal, &requests, &poll, chain::NameNow::There);
            barrier.wait();
            assert!(settled);
            window.join().unwrap()
        });
        assert!(kept.reopen().entries().is_empty());
        assert!(!give_up_pending(&unclear, "me", "alice"), "orphaned hold");
        let result = send_reserved(
            &journal,
            &requests,
            &unclear,
            "me",
            target(false),
            async || Err(chain::GiveUpError::Unconfirmed("timeout".into())),
        )
        .await;
        assert_eq!(result, Err(CoreError::Unclear));
        let current = attempt();
        assert_ne!(current.key, stale.key);
        assert!(!settle_one(
            &unclear,
            &journal,
            &requests,
            &stale,
            chain::NameNow::Gone
        ));
        assert!(!unclear.waits("me", |w| stale.watches(w)));
        assert!(unclear.waits("me", |w| current.watches(w)));
        assert!(settle_one(
            &unclear,
            &journal,
            &requests,
            &current,
            chain::NameNow::Gone
        ));
        assert!(!give_up_pending(&unclear, "me", "alice"));
        assert_eq!(kept.reopen().finished_entries().len(), 1);
    }

    #[tokio::test]
    async fn a_delayed_proof_cannot_complete_a_different_give_up() {
        let (kept, journal) = Kept::new("give-up-stale-proof");
        let unclear = sent::Unclear::default();
        let requests = kept.requests();
        let reserve = async || {
            send_reserved(
                &journal,
                &requests,
                &unclear,
                "me",
                target(false),
                async || Err(chain::GiveUpError::Unconfirmed("timeout".into())),
            )
            .await
        };
        assert_eq!(reserve().await, Err(CoreError::Unclear));
        let old = Attempt::from_entry(in_transit_entry(&journal, "me", "alice").unwrap()).unwrap();
        assert!(settle_one(
            &unclear,
            &journal,
            &requests,
            &old,
            chain::NameNow::Gone
        ));
        assert_eq!(reserve().await, Err(CoreError::Unclear));
        assert!(!settle_one(
            &unclear,
            &journal,
            &requests,
            &old,
            chain::NameNow::Gone
        ));
        assert!(give_up_pending(&unclear, "me", "alice"));
        assert_eq!(kept.reopen().entries().len(), 2);
        assert_eq!(kept.reopen().finished_entries().len(), 1);
    }

    #[tokio::test]
    async fn direct_give_up_keeps_the_cost_and_retires_the_winner() {
        let (kept, journal) = Kept::new("give-up-direct");
        kept.winner();
        send_reserved(
            &journal,
            &kept.requests(),
            &sent::Unclear::default(),
            "me",
            target(true),
            async || Ok(Some(17)),
        )
        .await
        .unwrap();
        assert!(kept.requests().load().is_empty());
        let entries = kept.reopen().entries();
        assert_eq!(entries.len(), 1);
        assert!(entries[0].cost_known && entries[0].key.is_none());
        assert_eq!(entries[0].spent, 17);
        assert!(done(&journal, "me", "alice"));
    }

    /// A give-up line «in transit» of `label` by `acting`, sent `ago` seconds ago.
    fn sent_ago(journal: &journal::Journal, (acting, label): (&str, &str), ago: i64) {
        let mut sent_line = line(acting, label, false, true, None);
        sent_line.at = now() - ago;
        if let Some(journal::Kind::NameGivenUp { ended_at, .. }) = &mut sent_line.kind {
            *ended_at = Some(sent_line.at);
        }
        journal.put(sent_line);
    }

    /// Whether History has the give-up of `label` by `acting`, done (no longer in transit).
    fn done(journal: &journal::Journal, acting: &str, label: &str) -> bool {
        journal.entries().into_iter().any(|e| {
            matches!(&e.kind, Some(journal::Kind::NameGivenUp { label: l, sending: false, .. })
                if l == label && e.identity.as_deref() == Some(acting))
        })
    }

    /// A give-up «in transit» is closed by the poll asking the network of that very name, with
    /// no window opened on it. The wallet's own list still has every name here (a read of the
    /// names only adds to it), so only the network's word counts: not registered — the line is
    /// done and kept, even long past the quiet, and nothing is held; still there within the
    /// quiet — the line waits; still there after it — the line goes; a failed read — the line
    /// waits, however old. Mutants: «gone» read as «still there» (the list's answer) → red;
    /// a failed read taken as «still there» → red.
    #[tokio::test]
    async fn the_networks_word_of_a_name_closes_its_give_up_in_transit() {
        let (folder, journal) = Kept::new("give-up-look");
        let unclear = sent::Unclear::default();
        sent_ago(&journal, ("me", "alice"), 100_000);
        sent_ago(&journal, ("me", "carol"), 10);
        sent_ago(&journal, ("me", "dave"), 100_000);
        sent_ago(&journal, ("me", "erin"), 100_000);
        let mut asked = Vec::new();
        let look = |a: Arc<Attempt>| {
            let acting = &a.acting;
            let label = a.label.as_str();
            asked.push(format!("{acting}:{label}"));
            std::future::ready(match label {
                "alice" => chain::NameNow::Gone,
                "erin" => chain::NameNow::Unknown,
                _ => chain::NameNow::There,
            })
        };
        assert!(
            settle_give_ups(
                &unclear,
                &journal,
                &folder.requests(),
                None,
                |_| std::future::ready(()),
                look
            )
            .await
        );
        assert_eq!(asked.len(), 4, "each name is asked of, by itself");
        assert!(
            done(&journal, "me", "alice"),
            "gone: given up, the line stays"
        );
        assert!(
            !unclear.waits("me", |w| gives_up(w, "alice")),
            "nothing held"
        );
        assert!(
            in_transit(&journal, "me", "carol").is_some(),
            "in its quiet"
        );
        assert!(unclear.on_their_way("me", |p| gives_up(&p.watch, "carol")));
        assert_eq!(in_transit(&journal, "me", "dave"), None, "past its quiet");
        assert!(!done(&journal, "me", "dave"), "not given up: the line goes");
        assert!(in_transit(&journal, "me", "erin").is_some(), "not known");
        assert!(
            give_up_pending(&unclear, "me", "erin"),
            "a failed read cannot authorize a retry"
        );
        assert!(
            !give_up_pending(&unclear, "me", "dave"),
            "a fresh read after the wait permits a retry"
        );
        // Nothing left to close: the round says so, and nothing is drawn again for it.
        let still = |_| std::future::ready(chain::NameNow::Unknown);
        assert!(
            !settle_give_ups(
                &unclear,
                &journal,
                &folder.requests(),
                None,
                |_| std::future::ready(()),
                still
            )
            .await
        );
    }

    /// Only the lines of the identity asked for are looked at; another's is left alone.
    #[tokio::test]
    async fn a_give_up_of_another_identity_is_left_alone() {
        let (folder, journal) = Kept::new("give-up-other");
        let unclear = sent::Unclear::default();
        sent_ago(&journal, ("me", "alice"), 10);
        sent_ago(&journal, ("you", "alice"), 10);
        // The real names poll is spawned. Exercise the same Send + 'static
        // boundary and suspend while the selected attempt is in use.
        let requests = folder.requests();
        let (journal, closed, forgotten) = tokio::spawn(async move {
            let mut forgotten = Vec::new();
            let closed = settle_give_ups(
                &unclear,
                &journal,
                &requests,
                Some("me"),
                |a| {
                    forgotten.push((a.acting.clone(), a.label.clone()));
                    std::future::ready(())
                },
                |a| async move {
                    tokio::task::yield_now().await;
                    assert_eq!(a.acting, "me");
                    chain::NameNow::Gone
                },
            )
            .await;
            (journal, closed, forgotten)
        })
        .await
        .unwrap();
        assert!(closed);
        assert_eq!(forgotten, [("me".to_owned(), "alice".to_owned())]);
        assert!(done(&journal, "me", "alice"));
        assert!(in_transit(&journal, "you", "alice").is_some(), "another's");
    }

    /// An unconfirmed give-up holds another of the same name while it may land, of that name
    /// and identity only.
    #[test]
    fn an_unconfirmed_give_up_holds_another_of_the_name() {
        let unclear = sent::Unclear::default();
        let before = std::time::Instant::now();
        let _ = unclear.not_seen(sent::Pending::new(
            "me".into(),
            sent::Watch::NameGone {
                label: "alice".into(),
                key: "attempt".into(),
            },
            None,
            None,
            Some("me".into()),
        ));
        assert!(unclear.on_their_way("me", |p| gives_up(&p.watch, "Alice")));
        assert!(
            !unclear.give_up_quiet_at("attempt", before + sent::QUIET - Duration::from_millis(1))
        );
        assert!(unclear.give_up_quiet_at("attempt", std::time::Instant::now() + sent::QUIET));
        assert!(!unclear.on_their_way("me", |p| gives_up(&p.watch, "bob")));
        assert!(!unclear.on_their_way("you", |p| gives_up(&p.watch, "alice")));
    }
}

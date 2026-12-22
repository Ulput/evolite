//! FEAT-0069 stage 1: the masternode proposals, read with proof on the person's asking — never
//! in the background while the screen is closed. A page read is kept 2 minutes: going back and
//! forth between «Open» and «Closed» reads nothing again. Below Platform protocol 15 nothing is
//! read ([`gate`]).
//!
//! Stage 3: a yes/no question asked as the shown identity, 0.5 DASH into the vote. A question
//! not known to have gone through holds the next one until a proof of the signed transaction
//! settles it — the fund is not paid twice for one question.

use crate::real::*;
use evolite_api::features::{Feature, PROTOCOL_15, active};
/// Said when the network is not proved at protocol 15 (yet): by the gate, or by the SDK's own
/// refusal. Nothing was sent.
pub(in crate::real) fn network_not_ready(needs: u32) -> CoreError {
    CoreError::NotAvailable(format!(
        tr!(
            "The network has not moved to Dash Platform protocol {} yet. This will appear by itself."
        ),
        needs
    ))
}

/// FEAT-0068 §2, shared with FEAT-0069: `feature` refused unless the network is proved at the
/// protocol it needs.
pub(in crate::real) async fn gate(chain: &Chain, feature: Feature) -> Result<(), CoreError> {
    let network = crate::network::current();
    let known = chain.proven_protocol().await;
    // Not proved yet this run: one look, as the snapshot's round would.
    let known = match known {
        Some(_) => known,
        None => chain.look_for_protocol(PROTOCOL_15).await,
    };
    if active(feature, network, known) {
        Ok(())
    } else {
        Err(network_not_ready(PROTOCOL_15))
    }
}

use evolite_api::proposals::{ProposalRetry, ProposalsPage, Question};
use evolite_local::voting::VotingKeys;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

/// How long a page read is shown without reading it again.
pub(in crate::real) const PROPOSALS_KEPT: Timestamp = 2 * 60;

/// The pages read lately, by (closed or open, the page after which).
#[derive(Default)]
pub(in crate::real) struct ProposalPages {
    pages: std::sync::Mutex<HashMap<(bool, Option<String>), ProposalsPage>>,
    generation: std::sync::atomic::AtomicU64,
}

impl ProposalPages {
    /// The page kept for `key`, if it was read less than [`PROPOSALS_KEPT`] before `now`.
    pub(in crate::real) fn fresh(
        &self,
        key: &(bool, Option<String>),
        now: Timestamp,
    ) -> Option<ProposalsPage> {
        let pages = self.pages.lock().unwrap_or_else(|e| e.into_inner());
        pages
            .get(key)
            .filter(|p| (0..PROPOSALS_KEPT).contains(&(now - p.read_at)))
            .cloned()
    }

    fn begin(&self, refresh: bool) -> u64 {
        if refresh {
            self.clear();
        }
        self.generation.load(std::sync::atomic::Ordering::SeqCst)
    }

    fn keep(&self, generation: u64, key: (bool, Option<String>), page: ProposalsPage) {
        let mut pages = self.pages.lock().unwrap_or_else(|e| e.into_inner());
        if generation == self.generation.load(std::sync::atomic::Ordering::SeqCst) {
            pages.insert(key, page);
        }
    }

    /// Forgets every page: a question asked shows at the next look.
    pub(in crate::real) fn clear(&self) {
        let mut pages = self.pages.lock().unwrap_or_else(|e| e.into_inner());
        self.generation
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        pages.clear();
    }
}

/// No proof, no release. A failed disk write must also leave the hold intact.
fn settle(
    journal: &journal::Journal,
    owner: &str,
    hash: [u8; 32],
    proof: Option<(bool, Duffs)>,
) -> Option<bool> {
    let (executed, fee) = proof?;
    journal
        .finish_proposal(owner, hash, executed, fee)
        .then_some(executed)
}

async fn reconcile(
    chain: &Chain,
    journal: &journal::Journal,
    pages: &ProposalPages,
    owner: &str,
    hash: [u8; 32],
) -> Option<bool> {
    // A prepared-only attempt has never been handed to the network. Do not
    // disclose its hash to a node or wait for a proof that cannot exist.
    if matches!(journal.proposal_payload(owner, hash), Some((_, false))) {
        return None;
    }
    let proof = chain.proposal_execution(owner, hash).await;
    let executed = settle(journal, owner, hash, proof)?;
    pages.clear();
    Some(executed)
}

type WalletKeys = std::sync::Mutex<Option<VotingKeys>>;

/// Immutable review data and the exact signed payload. Never sent to diagnostics.
#[derive(serde::Serialize, serde::Deserialize)]
struct SavedQuestion {
    title: String,
    description: String,
    url: Option<String>,
    pass_percent: u8,
    min_turnout_percent: u8,
    ends_in_days: u8,
    end_date: u64,
    bytes: Vec<u8>,
}

impl SavedQuestion {
    fn question(&self) -> Question {
        Question {
            title: self.title.clone(),
            description: self.description.clone(),
            url: self.url.clone(),
            pass_percent: self.pass_percent,
            min_turnout_percent: self.min_turnout_percent,
            ends_in_days: self.ends_in_days,
        }
    }

    fn load(
        journal: &journal::Journal,
        store: &WalletKeys,
        owner: &str,
        hash: [u8; 32],
    ) -> Option<(Self, bool)> {
        let (sealed, may_have_sent) = journal.proposal_payload(owner, hash)?;
        let plain = store
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()?
            .open_proposal(owner, &hash, &sealed)?;
        let saved: Self = serde_json::from_slice(&plain).ok()?;
        (<[u8; 32]>::from(Sha256::digest(&saved.bytes)) == hash).then_some((saved, may_have_sent))
    }
}

struct Submission<'a> {
    journal: &'a journal::Journal,
    store: &'a WalletKeys,
    owner: &'a str,
    question: &'a Question,
    resume: Option<[u8; 32]>,
}

impl Submission<'_> {
    /// Called under the identity spend lock. A retry can never fall through to the
    /// signer, even if a concurrent proof has removed the reservation.
    async fn stage(
        &self,
        prepare: impl std::future::Future<Output = Result<(Vec<u8>, u64), CoreError>>,
    ) -> Result<([u8; 32], SavedQuestion), CoreError> {
        let owner = self.owner;
        if let Some(hash) = self.resume {
            let (saved, _) = SavedQuestion::load(self.journal, self.store, owner, hash)
                .filter(|(s, _)| s.question() == *self.question)
                .ok_or_else(question_on_its_way)?;
            return Ok((hash, saved));
        }
        if let Some((_, hash)) = self
            .journal
            .pending_proposals()
            .into_iter()
            .find(|(id, _)| id == owner)
            && !self.journal.discard_unsubmitted_proposal(owner, hash)
        {
            return Err(question_on_its_way());
        }
        let (bytes, end_date) = prepare.await?;
        let hash = Sha256::digest(&bytes).into();
        let q = self.question;
        let saved = SavedQuestion {
            title: q.title.clone(),
            description: q.description.clone(),
            url: q.url.clone(),
            pass_percent: q.pass_percent,
            min_turnout_percent: q.min_turnout_percent,
            ends_in_days: q.ends_in_days,
            end_date,
            bytes,
        };
        let plain = Zeroizing::new(serde_json::to_vec(&saved).map_err(|_| save_failed())?);
        let sealed = self
            .store
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .ok_or_else(|| CoreError::NotAvailable(tr!("The wallet is locked").into()))?
            .seal_proposal(owner, &hash, &plain)
            .ok_or_else(save_failed)?;
        if !self
            .journal
            .reserve_proposal(owner, hash, &q.title, now(), sealed)
        {
            return Err(save_failed());
        }
        Ok((hash, saved))
    }

    /// The transport future must not even be polled before this commit succeeds.
    async fn transmit<T>(
        &self,
        hash: [u8; 32],
        send: impl std::future::Future<Output = T>,
    ) -> Result<T, CoreError> {
        if self.resume.is_some_and(|expected| expected != hash)
            || !self
                .journal
                .begin_proposal(self.owner, hash, self.resume.is_some())
        {
            return Err(question_on_its_way());
        }
        Ok(send.await)
    }
}

fn save_failed() -> CoreError {
    CoreError::NotAvailable(tr!("Could not save the proposal. Nothing was sent.").into())
}

fn question_on_its_way() -> CoreError {
    CoreError::NotAvailable(
        tr!("This question is unconfirmed. Refresh the polls to check its status.").into(),
    )
}

pub(in crate::real) fn validate(
    question: &Question,
    fund_understood: bool,
) -> Result<(), CoreError> {
    if !fund_understood {
        return Err(CoreError::NotAvailable(
            tr!("Confirm that the 0.5 DASH are not returned").into(),
        ));
    }
    let question = question.plain();
    if question.fault().is_some() {
        return Err(CoreError::NotAvailable(
            tr!("The question does not fit the network's limits").into(),
        ));
    }
    Ok(())
}

impl Real {
    /// FEAT-0069 stage 3: `question` asked as the shown identity, in the background — its fund
    /// not returned: without `fund_understood` nothing is sent. Checked against the contract's
    /// limits before anything; an earlier question not known to have gone through is settled
    /// first. Only an explicit retry can transmit a previously signed operation.
    /// A late success ends this invocation without sending again.
    /// `Done { what: DoneWhat::Proposal }`.
    pub(in crate::real) async fn create_proposal(
        &self,
        question: Question,
        fund_understood: bool,
        resume: Option<[u8; 32]>,
    ) -> Result<(), CoreError> {
        validate(&question, fund_understood)?;
        let question = question.plain();
        let (id, keys) = self.dashpay_ready()?;
        let needed = evolite_api::proposals::QUESTION_FUND + self.fees_now(0).await.document_write;
        let Some(busy) = self.identity_busy.take() else {
            return Err(super::identity_keys::identity_busy());
        };
        let chain = self.chain.clone();
        let refresh = self.refresher();
        let pages = self.proposal_pages.clone();
        let pinned = self.shown_now(id);
        let ask = self.spend_ask;
        let journal = self.journal.clone();
        let store = self.voting.clone();
        let locked = self.vote_lock.subscribe();
        self.answer_later("task:create_proposal", async move {
            let result = async {
                gate(&chain, Feature::Proposals).await?;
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
                if let Some((owner, hash)) = journal
                    .pending_proposals()
                    .into_iter()
                    .find(|(owner, _)| owner == &acting)
                {
                    if let Some(executed) = reconcile(&chain, &journal, &pages, &owner, hash).await
                    {
                        return match (executed, resume == Some(hash)) {
                            (true, true) => Ok(()),
                            (true, false) => Err(CoreError::NotAvailable(
                                tr!("This question was already asked: it is in the list").into(),
                            )),
                            (false, _) => Err(CoreError::Failed(tr!("Rejected").into())),
                        };
                    }
                }
                if locked.has_changed().unwrap_or(true) {
                    return Err(CoreError::NotAvailable(tr!("The wallet is locked").into()));
                }
                let submission = Submission {
                    journal: &journal,
                    store: &store,
                    owner: &acting,
                    question: &question,
                    resume,
                };
                let (hash, saved) = submission
                    .stage(async {
                        chain
                            .prepare_proposal(&wallet, &keys, &me, &question, needed)
                            .await
                            .map_err(|error| match error {
                                chain::ProposalError::NotAtProtocol { needs } => {
                                    network_not_ready(needs)
                                }
                                chain::ProposalError::Failed(why) => CoreError::Failed(why),
                            })
                    })
                    .await?;
                let sender = chain
                    .proposal_sender(&acting, hash, &saved.bytes, saved.end_date)
                    .await
                    .map_err(CoreError::Failed)?;
                if locked.has_changed().unwrap_or(true) {
                    return Err(CoreError::NotAvailable(tr!("The wallet is locked").into()));
                }
                let delivery = submission.transmit(hash, sender.submit()).await?;
                // Even an apparent rejection may follow a successful earlier dispatch.
                // Neither a transport error nor the wait response is a receipt.
                let result = reconcile(&chain, &journal, &pages, &acting, hash).await;
                let _ = chain.identity_credits(&wallet, &me, true).await;
                match result {
                    Some(true) => Ok(()),
                    Some(false) => Err(CoreError::Failed(tr!("Rejected").into())),
                    None if delivery.is_err() => Err(CoreError::Unclear),
                    None => Err(question_on_its_way()),
                }
            }
            .await;
            drop(busy);
            refresh();
            Event::Done {
                what: DoneWhat::Proposal,
                result,
                ask,
            }
        });
        Ok(())
    }

    /// A page of the proposals, in the background: [`Event::Proposals`]. A kept page answers at
    /// once. The diag journal says how many were read, nothing of them.
    pub(in crate::real) fn read_proposals(
        &self,
        ask: u64,
        ended: bool,
        after: Option<String>,
        refresh: bool,
    ) {
        let key = (ended, after.clone());
        let chain = self.chain.clone();
        let pages = self.proposal_pages.clone();
        let journal = self.journal.clone();
        let store = self.voting.clone();
        let changed = self.refresher();
        let generation = pages.begin(refresh);
        let locked = self.vote_lock.subscribe();
        self.answer_later("task:read_proposals", async move {
            let mut active = false;
            let result = async {
                gate(&chain, Feature::Proposals).await?;
                active = true;
                for (owner, hash) in journal.pending_proposals() {
                    if reconcile(&chain, &journal, &pages, &owner, hash)
                        .await
                        .is_some()
                    {
                        changed();
                    }
                }
                if !refresh && let Some(page) = pages.fresh(&key, now()) {
                    return Ok(page);
                }
                let page = chain
                    .proposals(ended, after.as_deref(), now())
                    .await
                    .map_err(CoreError::Failed)?;
                crate::diag::record(crate::diag::Record::ProposalsRead {
                    count: u32::try_from(page.items.len()).unwrap_or(u32::MAX),
                });
                pages.keep(generation, key, page.clone());
                Ok(page)
            }
            .await;
            let retries = if !active || locked.has_changed().unwrap_or(true) {
                Vec::new()
            } else {
                journal
                    .pending_proposals()
                    .into_iter()
                    .filter_map(|(owner, hash)| {
                        let (saved, may_have_sent) =
                            SavedQuestion::load(&journal, &store, &owner, hash)?;
                        Some(ProposalRetry {
                            may_have_sent,
                            owner,
                            hash,
                            question: saved.question(),
                            end_date: Timestamp::try_from(saved.end_date / 1000).ok()?,
                        })
                    })
                    .collect()
            };
            Event::Proposals {
                retries,
                ask,
                ended,
                after,
                result,
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn terms() -> Question {
        Question {
            title: "Same title".into(),
            description: "Review this exact text".into(),
            url: None,
            pass_percent: 60,
            min_turnout_percent: 20,
            ends_in_days: 14,
        }
    }

    /// Drop every in-memory owner of the reservation first, then reopen the real
    /// history and wallet key. No network or identity signer is available on restart.
    #[tokio::test]
    async fn proposal_crash_before_transport_recovers_the_same_signed_bytes() {
        use std::cell::Cell;
        let core = crate::real::tests::core_with_vault("poll-before-send", "pw");
        let open = || {
            (
                journal::Journal::new(core.paths.journal.clone()),
                WalletKeys::new(Some(VotingKeys::open(
                    core.paths.voting.clone(),
                    &[5; 64],
                    "wallet",
                ))),
            )
        };
        let q = terms();
        let signs = Cell::new(0);
        let sends = Cell::new(0);
        let bytes = b"fixture signed question";
        let hash = {
            let (journal, store) = open();
            let op = Submission {
                journal: &journal,
                store: &store,
                owner: "me",
                question: &q,
                resume: None,
            };
            let (hash, _) = op
                .stage(async {
                    signs.set(signs.get() + 1);
                    Ok((bytes.to_vec(), 123456))
                })
                .await
                .unwrap();
            assert!(journal.finished_entries().is_empty());
            assert_eq!(sends.get(), 0);
            hash
        };
        let disk = std::fs::read_to_string(&core.paths.journal).unwrap();
        assert!(!disk.contains("Review this exact text"));
        let (journal, store) = open();
        assert_eq!(journal.pending_proposals(), vec![("me".into(), hash)]);
        let wrong = WalletKeys::new(Some(VotingKeys::open(
            core.paths.voting.clone(),
            &[6; 64],
            "wallet",
        )));
        assert!(SavedQuestion::load(&journal, &wrong, "me", hash).is_none());
        let op = Submission {
            journal: &journal,
            store: &store,
            owner: "me",
            question: &q,
            resume: Some(hash),
        };
        let other = Question {
            description: "changed".into(),
            ..q.clone()
        };
        let edited = Submission {
            question: &other,
            ..op
        };
        assert!(
            edited
                .stage(async { panic!("retry must never sign") })
                .await
                .is_err()
        );
        let (sealed, sent) = journal.proposal_payload("me", hash).unwrap();
        assert!(!sent);
        {
            let held = store.lock().unwrap();
            let keys = held.as_ref().unwrap();
            assert!(keys.open_proposal("another", &hash, &sealed).is_none());
            assert!(keys.open_proposal("me", &[0; 32], &sealed).is_none());
            assert!(
                keys.open_proposal("me", &hash, &sealed[..sealed.len() - 2])
                    .is_none()
            );
        }
        let (same, saved) = op
            .stage(async { panic!("retry must never sign") })
            .await
            .unwrap();
        assert_eq!(same, hash);
        assert_eq!(saved.end_date, 123456);
        op.transmit(same, async {
            let (disk, _) = open();
            assert!(
                !disk.discard_unsubmitted_proposal("me", hash),
                "fence before transport"
            );
            assert_eq!(saved.bytes, bytes.to_vec());
            sends.set(sends.get() + 1);
        })
        .await
        .unwrap();
        assert_eq!(settle(&journal, "me", hash, Some((true, 8))), Some(true));
        assert_eq!((signs.get(), sends.get()), (1, 1));
        assert_eq!(journal.finished_entries().len(), 1);
        assert_eq!(
            journal.finished_entries()[0].spent,
            evolite_api::proposals::QUESTION_FUND + 8
        );
        assert!(
            op.stage(async { panic!("a stale retry must not sign") })
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn proposal_crash_at_transport_boundary_only_allows_the_same_attempt() {
        let core = crate::real::tests::core_with_vault("poll-at-boundary", "pw");
        let q = terms();
        let store = WalletKeys::new(Some(VotingKeys::open(
            core.paths.voting.clone(),
            &[5; 64],
            "wallet",
        )));
        let hash = {
            let journal = journal::Journal::new(core.paths.journal.clone());
            let op = Submission {
                journal: &journal,
                store: &store,
                owner: "me",
                question: &q,
                resume: None,
            };
            let (hash, _) = op
                .stage(async { Ok((vec![1, 2, 3], 123456)) })
                .await
                .unwrap();
            // The marker is durable, but the transport may have sent zero bytes.
            assert!(journal.begin_proposal("me", hash, false));
            hash
        };
        let journal = journal::Journal::new(core.paths.journal.clone());
        assert!(journal.proposal_payload("me", hash).unwrap().1);
        let fresh = Submission {
            journal: &journal,
            store: &store,
            owner: "me",
            question: &q,
            resume: None,
        };
        assert!(
            fresh
                .stage(async { panic!("must not sign a replacement") })
                .await
                .is_err()
        );
        assert!(
            fresh
                .transmit(hash, async { panic!("unreviewed send") })
                .await
                .is_err()
        );
        let retry = Submission {
            resume: Some(hash),
            ..fresh
        };
        let (same, saved) = retry
            .stage(async { panic!("retry must not sign") })
            .await
            .unwrap();
        assert_eq!(same, hash);
        retry
            .transmit(same, async { assert_eq!(saved.bytes, vec![1, 2, 3]) })
            .await
            .unwrap();
        assert_eq!(settle(&journal, "me", hash, Some((true, 9))), Some(true));
        assert_eq!(journal.finished_entries().len(), 1);
    }

    #[tokio::test]
    async fn proposal_lost_reply_after_acceptance_never_signs_or_charges_twice() {
        use std::cell::Cell;
        let core = crate::real::tests::core_with_vault("poll-after-accept", "pw");
        let q = terms();
        let signs = Cell::new(0);
        let accepted = Cell::new(None);
        let hash = {
            let store = WalletKeys::new(Some(VotingKeys::open(
                core.paths.voting.clone(),
                &[5; 64],
                "wallet",
            )));
            let journal = journal::Journal::new(core.paths.journal.clone());
            let op = Submission {
                journal: &journal,
                store: &store,
                owner: "me",
                question: &q,
                resume: None,
            };
            let (hash, saved) = op
                .stage(async {
                    signs.set(signs.get() + 1);
                    Ok((vec![9, 8, 7], 123456))
                })
                .await
                .unwrap();
            let reply = op
                .transmit(hash, async {
                    let delivered: [u8; 32] = Sha256::digest(&saved.bytes).into();
                    assert!(accepted.replace(Some(delivered)).is_none());
                    Err::<(), _>("reply lost")
                })
                .await
                .unwrap();
            assert!(reply.is_err());
            assert_eq!(settle(&journal, "me", hash, None), None);
            hash
        };
        let journal = journal::Journal::new(core.paths.journal.clone());
        let store = WalletKeys::new(Some(VotingKeys::open(
            core.paths.voting.clone(),
            &[5; 64],
            "wallet",
        )));
        let changed = Question {
            title: "Another question".into(),
            ..q
        };
        let op = Submission {
            journal: &journal,
            store: &store,
            owner: "me",
            question: &changed,
            resume: None,
        };
        for _ in 0..2 {
            assert_eq!(settle(&journal, "me", hash, None), None);
            assert!(
                op.stage(async {
                    signs.set(signs.get() + 1);
                    Ok((vec![8], 123456))
                })
                .await
                .is_err()
            );
            assert_eq!(journal.pending_proposals(), vec![("me".into(), hash)]);
        }
        let proof = (accepted.get() == Some(hash)).then_some((true, 12));
        assert_eq!(settle(&journal, "me", hash, proof), Some(true));
        assert_eq!(settle(&journal, "me", hash, proof), Some(true));
        assert_eq!(signs.get(), 1);
        let (rows, done) = (journal.entries(), journal.finished_entries());
        assert_eq!((rows.len(), done.len()), (1, 1));
        assert_eq!(done[0].spent, evolite_api::proposals::QUESTION_FUND + 12);
        assert!(journal.proposal_payload("me", hash).is_none());
    }

    fn page(read_at: Timestamp) -> ProposalsPage {
        ProposalsPage {
            items: Vec::new(),
            next: None,
            read_at,
        }
    }

    #[test]
    fn an_earlier_question_is_settled_before_another() {
        let path = std::env::temp_dir().join(format!(
            "evolite-question-{}-{:?}.json",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_file(&path);
        let journal = journal::Journal::new(path.clone());
        assert!(journal.reserve_proposal("me", [1; 32], "Same", 1, "sealed".into()));
        assert!(journal.begin_proposal("me", [1; 32], false));
        for _ in 0..3 {
            assert_eq!(settle(&journal, "me", [1; 32], None), None);
            assert!(!journal.reserve_proposal("me", [2; 32], "Same", 10000, "sealed".into()));
        }
        assert_eq!(settle(&journal, "me", [2; 32], Some((true, 8))), None);
        assert_eq!(settle(&journal, "me", [1; 32], Some((true, 8))), Some(true));
        assert_eq!(journal.finished_entries().len(), 1);
        assert!(journal.reserve_proposal("me", [2; 32], "Same", 10001, "sealed".into()));
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn proposal_refresh_replaces_tallies_even_when_an_old_request_finishes_last() {
        use evolite_api::proposals::{Proposal, ProposalState};
        let pages = ProposalPages::default();
        let key = (false, None);
        let tally = |yes| ProposalsPage {
            items: vec![Proposal {
                id: "one".into(),
                title: "test".into(),
                description: String::new(),
                url: None,
                author: "author".into(),
                pass_percent: 60,
                min_turnout_percent: 10,
                end_date: 2000,
                state: ProposalState::Open {
                    yes,
                    no: 0,
                    abstain: 0,
                    total_estimate: None,
                },
            }],
            ..page(1000)
        };
        let old = pages.begin(false);
        pages.keep(old, key.clone(), tally(1));
        assert!(matches!(
            pages.fresh(&key, 1001).unwrap().items[0].state,
            ProposalState::Open { yes: 1, .. }
        ));
        let new = pages.begin(true);
        assert!(pages.fresh(&key, 1001).is_none());
        pages.keep(new, key.clone(), tally(5));
        pages.keep(old, key.clone(), tally(1));
        assert!(matches!(
            pages.fresh(&key, 1001).unwrap().items[0].state,
            ProposalState::Open { yes: 5, .. }
        ));
    }

    /// A page is kept 2 minutes, for its own key only; a clock gone back reads again.
    #[test]
    fn a_proposals_page_is_kept_two_minutes() {
        let pages = ProposalPages::default();
        let open = (false, None);
        pages.keep(pages.begin(false), open.clone(), page(1_000));
        assert!(pages.fresh(&open, 1_000).is_some());
        assert!(pages.fresh(&open, 1_000 + PROPOSALS_KEPT - 1).is_some());
        assert!(
            pages.fresh(&open, 1_000 + PROPOSALS_KEPT).is_none(),
            "stale"
        );
        assert!(pages.fresh(&open, 999).is_none(), "clock went back");
        assert!(pages.fresh(&(true, None), 1_000).is_none(), "another key");
    }
}

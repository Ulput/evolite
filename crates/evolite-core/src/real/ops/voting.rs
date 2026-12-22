//! Import, remove and enumerate voting keys belonging to the open wallet.

mod proposals;
use crate::real::*;
use evolite_api::voting::{Choice, NotSent, Outcome, Readiness, VotesByNode};
use evolite_chain::voting::{VotingKey, phrase_voting_key};
use evolite_chain::voting::{address_of, parse_voting_key};
use evolite_local::voting::{PendingVote, VotingKeys};
use std::collections::HashSet;

type Store = Arc<std::sync::Mutex<Option<VotingKeys>>>;

fn stored_choice(choice: &Choice) -> String {
    match choice {
        Choice::For(id) => format!("for:{id}"),
        Choice::Lock => "lock".into(),
        Choice::Abstain => "abstain".into(),
    }
}

fn persist_result(store: &Store, record: &PendingVote, outcome: &Outcome) -> bool {
    let code = match outcome {
        Outcome::Counted => 0,
        Outcome::Rejected { code } => *code,
        _ => return false,
    };
    store
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_mut()
        .is_some_and(|s| s.settle(record, code) == Ok(true))
}

struct Batch {
    ask: u64,
    label: String,
    choice: Choice,
    last_ok: bool,
    store: Store,
    chain: Arc<Chain>,
    out: Sender<Event>,
}

impl Batch {
    async fn check_contest(&self, node: &str, key: &VotingKey) -> Result<VotesByNode, NotSent> {
        let Ok((contest, _)) = self.chain.contest(&self.label).await else {
            return Err(NotSent::Readiness(Readiness::Unread));
        };
        if contest.winner.is_some()
            || contest.contenders.is_empty()
            || matches!(&self.choice, Choice::For(id) if !contest.contenders.iter().any(|c| &c.identity == id))
        {
            return Err(NotSent::InvalidChoice);
        }
        self.chain
            .votes_by_node(node, &key.hash)
            .await
            .map_err(|_| NotSent::Readiness(Readiness::Unread))
    }

    async fn one(
        &self,
        node: &str,
        signer: &(VotingKey, VotingKeySource),
        attempted: &AtomicBool,
    ) -> Outcome {
        let key = &signer.0;
        self.cast(
            node,
            signer,
            attempted,
            self.check_contest(node, key),
            async {
                let signed = self
                    .chain
                    .prepare_vote(&self.label, &self.choice, node, key)
                    .await?;
                Ok((signed.nonce, signed.bytes.clone(), signed.submit()))
            },
        )
        .await
    }

    // Keep each network step lazy. In particular, submission must wait for durable reservation.
    async fn cast<F: Future<Output = Outcome>>(
        &self,
        node: &str,
        signer: &(VotingKey, VotingKeySource),
        attempted: &AtomicBool,
        check: impl Future<Output = Result<VotesByNode, NotSent>>,
        prepare: impl Future<Output = Result<(u64, Vec<u8>, F), String>>,
    ) -> Outcome {
        let (key, source) = signer;
        {
            let held = self.store.lock().unwrap_or_else(|e| e.into_inner());
            let Some(store) = held.as_ref() else {
                return Outcome::NotSent(NotSent::Locked);
            };
            if store.pending(node, &self.label).is_some() {
                return Outcome::NotSent(NotSent::Readiness(Readiness::Unclear));
            }
        }
        let mut votes = match check.await {
            Ok(votes) => votes,
            Err(reason) => return Outcome::NotSent(reason),
        };
        // The batch already holds the signer; typed keys are checked again before reservation.
        votes.has_key = true;
        let row = votes.for_contest(&self.label, false);
        match row.ready_for(&self.choice) {
            Readiness::Ready => {}
            Readiness::Last if self.last_ok => {}
            Readiness::Last => return Outcome::NotSent(NotSent::LastConfirmation),
            why => return Outcome::NotSent(NotSent::Readiness(why)),
        }
        let Ok((nonce, signed_transition, submit)) = prepare.await else {
            return Outcome::NotSent(NotSent::Preparation);
        };
        let record = PendingVote {
            pro_tx: node.into(),
            label: self.label.clone(),
            voter_hash: key.hash,
            choice: stored_choice(&self.choice),
            used: row.used,
            nonce,
            signed_transition,
        };
        {
            let mut held = self.store.lock().unwrap_or_else(|e| e.into_inner());
            let Some(store) = held.as_mut() else {
                return Outcome::NotSent(NotSent::Locked);
            };
            if *source == VotingKeySource::Typed && !store.has_key(&key.hash) {
                return Outcome::NotSent(NotSent::Readiness(Readiness::NoKey));
            }
            match store.reserve(record.clone()) {
                Ok(true) => {}
                Ok(false) => return Outcome::NotSent(NotSent::Readiness(Readiness::Unclear)),
                Err(_) => return Outcome::NotSent(NotSent::Storage),
            }
        }
        attempted.store(true, Ordering::SeqCst);
        let outcome = submit.await;
        if matches!(outcome, Outcome::Counted | Outcome::Rejected { .. })
            && !persist_result(&self.store, &record, &outcome)
        {
            return Outcome::Unclear;
        }
        outcome
    }

    fn emit(&self, node: String, outcome: Outcome) {
        let _ = self.out.send(Event::VoteOutcome {
            ask: self.ask,
            node,
            outcome,
        });
    }
}

async fn run_nodes<K, F: std::future::Future<Output = Outcome>>(
    nodes: Vec<String>,
    mut signers: HashMap<String, K>,
    mut locked: watch::Receiver<()>,
    mut send: impl FnMut(String, K, Arc<AtomicBool>) -> F,
    mut emit: impl FnMut(String, Outcome),
) {
    let mut interrupted = false;
    for node in nodes {
        let attempted = Arc::new(AtomicBool::new(false));
        let outcome = if interrupted || locked.has_changed().unwrap_or(true) {
            signers.clear();
            Outcome::NotSent(NotSent::Locked)
        } else if let Some(key) = signers.remove(&node) {
            tokio::select! { biased;
                _ = locked.changed() => {
                    interrupted = true;
                    signers.clear();
                    if attempted.load(Ordering::SeqCst) { Outcome::Unclear } else { Outcome::NotSent(NotSent::Locked) }
                }
                result = send(node.clone(), key, attempted.clone()) => result
            }
        } else {
            Outcome::NotSent(NotSent::MissingNode)
        };
        emit(node, outcome);
    }
}

fn history_for_display(
    result: Result<evolite_api::voting::VotesByNode, String>,
) -> evolite_api::voting::VotesByNode {
    match result {
        Ok(votes) => votes,
        Err(_) => evolite_api::voting::VotesByNode {
            read: false,
            ..Default::default()
        },
    }
}

async fn read_nodes<F: std::future::Future<Output = Option<evolite_api::voting::VotesByNode>>>(
    nodes: Vec<(String, [u8; 20], VotingKeySource)>,
    list_loaded: bool,
    ask: u64,
    mut lock: watch::Receiver<()>,
    out: &Sender<Event>,
    mut read: impl FnMut(String, [u8; 20], VotingKeySource) -> F,
) {
    let total = nodes.len();
    if total == 0 && list_loaded && matches!(lock.has_changed(), Ok(false)) {
        let _ = out.send(Event::NodeVotesRead {
            ask,
            node: None,
            votes: Default::default(),
            read: 0,
            total,
        });
    }
    for (index, (node, hash, source)) in nodes.into_iter().enumerate() {
        let Some(votes) = (tokio::select! { biased; _ = lock.changed() => return, votes = read(node.clone(), hash, source) => votes })
        else {
            return;
        };
        if !matches!(lock.has_changed(), Ok(false)) {
            return;
        }
        if out
            .send(Event::NodeVotesRead {
                ask,
                node: Some(node),
                votes,
                read: index + 1,
                total,
            })
            .is_err()
        {
            break;
        }
    }
}

async fn reconcile_votes<F: Future<Output = (PendingVote, Outcome)>>(
    store: &Store,
    node: &str,
    hash: &[u8; 20],
    source: VotingKeySource,
    mut votes: VotesByNode,
    lookup: impl Fn(PendingVote) -> F,
) -> Option<VotesByNode> {
    let pending = store
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()?
        .pending_for_node(node);
    for record in pending
        .into_iter()
        .filter(|v| !v.label.starts_with("poll:"))
    {
        // The lookup owns the snapshot across await and returns it for exact settlement.
        let (record, outcome) = lookup(record).await;
        persist_result(store, &record, &outcome);
    }
    let held = store.lock().unwrap_or_else(|e| e.into_inner());
    held.as_ref()?
        .apply_to_node_votes(node, source, hash, &mut votes);
    Some(votes)
}

impl Real {
    pub(in crate::real) async fn start_vote(
        &mut self,
        ask: u64,
        contest: String,
        choice: Choice,
        nodes: Vec<String>,
        last_ok: bool,
        password: Password,
    ) {
        let locked = self.vote_lock.subscribe();
        let batch = Batch {
            ask,
            label: dpns::normalized(&contest.to_lowercase()),
            choice,
            last_ok,
            store: self.voting.clone(),
            chain: self.chain.clone(),
            out: self.out.clone(),
        };
        let refuse = |why: NotSent| {
            for node in &nodes {
                batch.emit(node.clone(), Outcome::NotSent(why.clone()));
            }
        };
        if self
            .voting
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_none()
        {
            refuse(NotSent::Locked);
            return;
        }
        let Ok(permit) = self.vote_batch.clone().try_lock_owned() else {
            refuse(NotSent::Busy);
            return;
        };
        let signers = match self.voting_signers(&password, &nodes).await {
            Ok(signers) => signers,
            Err(error) => {
                refuse(NotSent::Password(error));
                return;
            }
        };
        tokio::spawn(async move {
            let _guard = permit;
            run_nodes(
                nodes,
                signers,
                locked,
                |node, key, attempted| {
                    let b = &batch;
                    async move { b.one(&node, &key, &attempted).await }
                },
                |node, outcome| batch.emit(node, outcome),
            )
            .await;
        });
    }

    pub(in crate::real) async fn voting_signers(
        &mut self,
        password: &Password,
        nodes: &[String],
    ) -> Result<HashMap<String, (VotingKey, VotingKeySource)>, CoreError> {
        let keys = self
            .open_vault_counted(password)
            .await
            .and_then(|(_, secret)| seed_of(&secret))
            .and_then(|seed| keys_from(seed_bytes(&seed)))?;
        let mut signers = HashMap::new();
        let network = crate::network::dash();
        for row in self
            .masternodes
            .iter()
            .flat_map(|(_, nodes)| nodes)
            .filter(|n| nodes.contains(&n.pro_tx))
        {
            let Some(hash) = row.voting_key else {
                continue;
            };
            let key = match row.can_vote {
                VotingKeySource::FromPhrase { index } => {
                    phrase_voting_key(&keys, network, index).ok()
                }
                VotingKeySource::Typed => self
                    .voting
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .as_ref()
                    .and_then(|store| store.wif(&hex(&hash)))
                    .and_then(|wif| parse_voting_key(&wif, network).ok()),
                VotingKeySource::No => None,
            };
            if let Some(key) = key.filter(|key| key.hash == hash) {
                signers.insert(row.pro_tx.clone(), (key, row.can_vote));
            }
        }
        Ok(signers)
    }

    pub(in crate::real) fn recheck_pending_votes(&self) {
        self.recheck_pending_polls();
        let Some(nodes) = self
            .voting
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|s| s.pending_nodes())
        else {
            return;
        };
        if !nodes.is_empty() {
            self.read_node_votes(0, Some(nodes));
        }
    }

    pub(in crate::real) fn read_node_votes(&self, ask: u64, selected: Option<Vec<String>>) {
        let locked = self.vote_lock.subscribe();
        let list_loaded = self.voting_list_loaded && self.masternodes.is_some();
        let selected = |id: &str| selected.as_ref().is_none_or(|s| s.iter().any(|n| n == id));
        let mut eligible: std::collections::BTreeMap<_, _> = self
            .masternodes
            .iter()
            .flat_map(|(_, nodes)| nodes)
            .filter(|node| node.can_vote != VotingKeySource::No && selected(&node.pro_tx))
            .filter_map(|node| Some((node.pro_tx.clone(), (node.voting_key?, node.can_vote))))
            .collect();
        {
            let held = self.voting.lock().unwrap_or_else(|e| e.into_inner());
            let Some(store) = held.as_ref() else {
                return;
            };
            for (id, hash) in store.journal_voters().filter(|(id, _)| selected(id)) {
                eligible
                    .entry(id.to_owned())
                    .or_insert((hash, VotingKeySource::No));
            }
        }
        let nodes = eligible
            .into_iter()
            .map(|(node, (hash, source))| (node, hash, source))
            .collect();
        let chain = self.chain.clone();
        let store = self.voting.clone();
        let out = self.out.clone();
        #[cfg(test)]
        let answer = tests::RECHECK.try_with(|answer| answer.clone()).ok();
        tokio::spawn(async move {
            read_nodes(
                nodes,
                list_loaded,
                ask,
                locked,
                &out,
                |node, hash, source| {
                    let chain = &chain;
                    let store = &store;
                    #[cfg(test)]
                    let answer = &answer;
                    async move {
                        let votes = history_for_display(chain.votes_by_node(&node, &hash).await);
                        reconcile_votes(store, &node, &hash, source, votes, |record| async move {
                            #[cfg(test)]
                            if let Some((expected, outcome)) = answer {
                                assert!(expected == &record);
                                return (record, outcome.clone());
                            }
                            let outcome = chain.pending_vote_outcome(&record).await;
                            (record, outcome)
                        })
                        .await
                    }
                },
            )
            .await;
        });
    }

    pub(in crate::real) async fn add_voting_key(
        &mut self,
        wif: &Password,
    ) -> Result<(), VotingKeyError> {
        if self
            .voting
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_none()
        {
            return Err(VotingKeyError::Locked);
        }
        let hash = parse_voting_key(wif.expose(), crate::network::dash())?.hash;
        let manager = self
            .chain
            .manager()
            .await
            .map_err(|_| VotingKeyError::ListLoading)?;
        let rows = manager.spv().masternode_list_summaries().await;
        self.add_voting_key_from_list(wif, hash, rows.as_deref())
    }

    pub(in crate::real) fn add_voting_key_from_list(
        &mut self,
        wif: &Password,
        hash: [u8; 20],
        rows: Option<&[platform_wallet::masternode::MasternodeListSummary]>,
    ) -> Result<(), VotingKeyError> {
        let matched = rows.map(|list| list.iter().any(|row| row.voting_key_id == hash));
        self.store_matched_voting_key(wif, hash, matched)
    }

    pub(in crate::real) fn store_matched_voting_key(
        &mut self,
        wif: &Password,
        hash: [u8; 20],
        matched: Option<bool>,
    ) -> Result<(), VotingKeyError> {
        match matched {
            None => return Err(VotingKeyError::ListLoading),
            Some(false) => return Err(VotingKeyError::NoNode),
            Some(true) => {}
        }
        let mut held = self.voting.lock().unwrap_or_else(|e| e.into_inner());
        let store = held.as_mut().ok_or(VotingKeyError::Locked)?;
        match store.add(Zeroizing::new(wif.expose().trim().to_owned()), &hash) {
            Ok(true) => {
                self.masternodes = None;
                Ok(())
            }
            Ok(false) => Err(VotingKeyError::AlreadyAdded),
            Err(evolite_local::voting::VotingError::Full) => Err(VotingKeyError::TooMany),
            Err(_) => Err(VotingKeyError::Storage),
        }
    }

    pub(in crate::real) fn remove_voting_key(
        &mut self,
        address: &str,
    ) -> Result<(), VotingKeyError> {
        let mut held = self.voting.lock().unwrap_or_else(|e| e.into_inner());
        let store = held.as_mut().ok_or(VotingKeyError::Locked)?;
        let hash = store.list().into_iter().map(|(hash, _)| hash).find(|hash| {
            decode_hash(hash).is_some_and(|h| address_of(h, crate::network::dash()) == address)
        });
        if let Some(hash) = hash {
            store.remove(&hash).map_err(|_| VotingKeyError::Storage)?;
            self.masternodes = None;
        }
        Ok(())
    }

    pub(in crate::real) fn typed_voting_hashes(&self) -> HashSet<[u8; 20]> {
        let held = self.voting.lock().unwrap_or_else(|e| e.into_inner());
        let Some(store) = held.as_ref() else {
            // Typed signing keys are unavailable while the wallet is locked.
            return HashSet::new();
        };
        store
            .list()
            .into_iter()
            .filter_map(|(hash, _)| decode_hash(&hash))
            .collect()
    }

    pub(in crate::real) fn voting_rows(&self, nodes: &[Masternode]) -> Vec<VotingKeyRow> {
        let mut rows: Vec<_> = self
            .typed_voting_hashes()
            .into_iter()
            .map(|hash| VotingKeyRow {
                address: address_of(hash, crate::network::dash()),
                nodes: self.voting_list_loaded.then(|| {
                    u16::try_from(nodes.iter().filter(|n| n.voting_key == Some(hash)).count())
                        .unwrap_or(u16::MAX)
                }),
            })
            .collect();
        rows.sort_by(|a, b| a.address.cmp(&b.address));
        rows
    }
}

fn decode_hash(text: &str) -> Option<[u8; 20]> {
    if text.len() != 40 || !text.is_ascii() {
        return None;
    }
    let mut hash = [0; 20];
    for (i, byte) in hash.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(hash)
}

#[cfg(test)]
#[path = "../../../../../tests/reliability/dpns/read_nodes.rs"]
mod reliability_dpns;

#[cfg(test)]
mod tests {
    use super::*;
    use evolite_chain::voting::{name_vote, offline, signed_vote};
    use std::future::ready;

    tokio::task_local! { pub(super) static RECHECK: (PendingVote, Outcome); }
    const LABEL: &str = "a11ce";
    const NODE: &str = "0707070707070707070707070707070707070707070707070707070707070707";
    const SOURCE: VotingKeySource = VotingKeySource::FromPhrase { index: 0 };

    fn signer() -> (VotingKey, VotingKeySource) {
        let keys = keys_from(&[7; 64]).unwrap();
        (
            phrase_voting_key(&keys, crate::network::dash(), 0).unwrap(),
            SOURCE,
        )
    }

    fn history(used: u16) -> VotesByNode {
        VotesByNode {
            read: true,
            allowed: 5,
            votes: [(LABEL.into(), (Choice::Abstain, used))].into(),
            ..Default::default()
        }
    }

    fn open_batch(core: &Real) -> Batch {
        let journal = VotingKeys::open(core.paths.voting.clone(), &[7; 64], "w1");
        Batch {
            ask: 1,
            label: LABEL.into(),
            choice: Choice::Lock,
            last_ok: false,
            store: Arc::new(std::sync::Mutex::new(Some(journal))),
            chain: core.chain.clone(),
            out: core.out.clone(),
        }
    }

    #[tokio::test]
    async fn locked_and_wrong_password_refuse_the_batch_without_a_reservation() {
        let mut core = crate::real::tests::core_with_vault("vote-password", "pw");
        let (out, events) = std::sync::mpsc::channel();
        core.out = out;
        for reason in [NotSent::Locked, NotSent::Password(CoreError::WrongPassword)] {
            core.start_vote(
                1,
                LABEL.into(),
                Choice::Lock,
                vec![NODE.into()],
                false,
                Password::new("wrong".into()),
            )
            .await;
            assert!(matches!(events.try_recv(), Ok(Event::VoteOutcome {
                ask: 1, node, outcome: Outcome::NotSent(why)
            }) if node == NODE && why == reason));
            assert!(core.vote_batch.try_lock().is_ok());
            assert!(!core.paths.voting.exists());
            if reason == NotSent::Locked {
                core.voting = open_batch(&core).store;
            }
        }
    }

    #[tokio::test]
    async fn a_batch_locked_before_cast_skips_the_contest_and_preparation() {
        let core = crate::real::tests::core_with_vault("vote-locked-before-cast", "pw");
        let batch = open_batch(&core);
        *batch.store.lock().unwrap() = None;
        let attempted = AtomicBool::new(false);
        let prepared = std::cell::Cell::new(false);
        let sent = std::cell::Cell::new(false);
        let prepare = async {
            prepared.set(true);
            Ok((1, vec![1], async {
                sent.set(true);
                Outcome::Counted
            }))
        };
        let outcome = batch
            .cast(
                NODE,
                &signer(),
                &attempted,
                async { panic!("a closed wallet must not query the contest") },
                prepare,
            )
            .await;
        assert_eq!(outcome, Outcome::NotSent(NotSent::Locked));
        assert!(!prepared.get());
        assert!(!attempted.load(Ordering::SeqCst));
        assert!(!sent.get());
        assert!(batch.store.lock().unwrap().is_none());
        assert!(!core.paths.voting.exists());
    }

    #[tokio::test]
    async fn refusals_before_reservation_never_submit_or_write_a_vote() {
        let core = crate::real::tests::core_with_vault("vote-refused", "pw");
        let batch = open_batch(&core);
        let mut signer = signer();
        let attempted = AtomicBool::new(false);
        let sends = std::cell::Cell::new(0);
        let prepare = || {
            ready(Ok((1, vec![1], async {
                sends.set(sends.get() + 1);
                Outcome::Counted
            })))
        };
        let mut refused = history(1);
        refused.key_refused = true;
        for (votes, reason) in [
            (
                VotesByNode::default(),
                NotSent::Readiness(Readiness::Unread),
            ),
            (refused, NotSent::Readiness(Readiness::KeyRefused)),
            (history(4), NotSent::LastConfirmation),
            (history(5), NotSent::Readiness(Readiness::NoVotesLeft)),
        ] {
            let result = batch
                .cast(NODE, &signer, &attempted, ready(Ok(votes)), prepare())
                .await;
            assert_eq!(result, Outcome::NotSent(reason));
        }
        let failure = ready(Err("preparation failed".into()));
        assert_eq!(
            batch
                .cast::<std::future::Ready<Outcome>>(
                    NODE,
                    &signer,
                    &attempted,
                    ready(Ok(history(1))),
                    failure
                )
                .await,
            Outcome::NotSent(NotSent::Preparation)
        );
        signer.1 = VotingKeySource::Typed;
        assert_eq!(
            batch
                .cast(NODE, &signer, &attempted, ready(Ok(history(1))), prepare())
                .await,
            Outcome::NotSent(NotSent::Readiness(Readiness::NoKey))
        );
        signer.1 = SOURCE;
        assert!(!core.paths.voting.exists());
        // A regular file cannot hold a journal underneath it.
        let blocked = core.paths.vault.join(evolite_local::voting::FILE);
        *batch.store.lock().unwrap() = Some(VotingKeys::open(blocked.clone(), &[7; 64], "w1"));
        assert_eq!(
            batch
                .cast(NODE, &signer, &attempted, ready(Ok(history(1))), prepare())
                .await,
            Outcome::NotSent(NotSent::Storage)
        );
        assert!(!attempted.load(Ordering::SeqCst));
        assert_eq!(sends.get(), 0);
        assert!(
            batch
                .store
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .pending_nodes()
                .is_empty()
        );
        assert!(!blocked.exists());
    }

    #[tokio::test]
    async fn pending_vote_restart_blocks_retries_until_the_exact_vote_is_proved() {
        use dpp::serialization::PlatformSerializable;
        use sha2::{Digest, Sha256};

        let signer = signer();
        let sign = |nonce| {
            signed_vote(
                name_vote(LABEL, &Choice::Lock).unwrap(),
                key_wallet::dashcore::ProTxHash::from_byte_array([7; 32]),
                &signer.0,
                nonce,
                dpp::version::PlatformVersion::latest(),
            )
        };
        let ours = sign(6).await.unwrap();
        let other = sign(7).await.unwrap();
        let bytes = ours.serialize_to_bytes().unwrap();
        let expected = PendingVote {
            pro_tx: NODE.into(),
            label: LABEL.into(),
            voter_hash: signer.0.hash,
            choice: "lock".into(),
            used: 3,
            nonce: 6,
            signed_transition: bytes.clone(),
        };
        for (i, error) in offline::broadcast_errors().into_iter().enumerate() {
            let core = crate::real::tests::core_with_vault(&format!("vote-restart-{i}"), "pw");
            let batch = open_batch(&core);
            let attempted = AtomicBool::new(false);
            let sends = std::cell::Cell::new(0);
            let submit = async {
                sends.set(sends.get() + 1);
                assert!(attempted.load(Ordering::SeqCst));
                let disk = VotingKeys::open(core.paths.voting.clone(), &[7; 64], "w1");
                assert!(disk.pending(NODE, LABEL) == Some(&expected));
                offline::failed_submission(error).await
            };
            assert_eq!(
                batch
                    .cast(
                        NODE,
                        &signer,
                        &attempted,
                        ready(Ok(history(3))),
                        ready(Ok((6, bytes.clone(), submit)))
                    )
                    .await,
                Outcome::Unclear
            );
            let blocked = Outcome::NotSent(NotSent::Readiness(Readiness::Unclear));
            let retry = AtomicBool::new(false);
            assert_eq!(batch.one(NODE, &signer, &retry).await, blocked);
            assert!(!retry.load(Ordering::SeqCst));
            drop(batch);
            let batch = open_batch(&core);
            // A second client cast the same choice. Even its proved success and a higher
            // vote count do not settle our bytes or authorize spending the last vote.
            let mut current = history(4);
            current.votes.insert(LABEL.into(), (Choice::Lock, 4));
            let view = reconcile_votes(
                &batch.store,
                NODE,
                &signer.0.hash,
                SOURCE,
                current.clone(),
                |record| {
                    assert!(record == expected);
                    let status = offline::in_block(&other, 0);
                    async move {
                        let outcome = offline::recheck(&record.signed_transition, status).await;
                        (record, outcome)
                    }
                },
            )
            .await
            .unwrap();
            assert!(view.results.is_empty());
            let row = view.for_contest(LABEL, false);
            assert_eq!(row.used, 4);
            assert_eq!(row.ready_for(&Choice::Abstain), Readiness::Unclear);
            let resubmit = async {
                sends.set(sends.get() + 1);
                Outcome::Counted
            };
            assert_eq!(
                batch
                    .cast(
                        NODE,
                        &signer,
                        &retry,
                        ready(Ok(history(3))),
                        ready(Ok((7, vec![7], resubmit)))
                    )
                    .await,
                blocked
            );
            assert!(!retry.load(Ordering::SeqCst));
            assert_eq!(sends.get(), 1);
            let code = if i % 2 == 0 { 0 } else { 40304 };
            let hash = Sha256::digest(&bytes).into();
            let view = reconcile_votes(
                &batch.store,
                NODE,
                &signer.0.hash,
                SOURCE,
                current.clone(),
                |record| {
                    assert!(record == expected);
                    let status = offline::in_block(&ours, code);
                    async move {
                        let outcome = offline::recheck(&record.signed_transition, status).await;
                        (record, outcome)
                    }
                },
            )
            .await
            .unwrap();
            assert_eq!(view.results.get(&(LABEL.into(), hash)), Some(&code));
            drop(batch);
            let reopened = open_batch(&core);
            let saved = reconcile_votes(
                &reopened.store,
                NODE,
                &signer.0.hash,
                SOURCE,
                current,
                |_| async { panic!("settled vote still pending") },
            )
            .await
            .unwrap();
            assert_eq!(saved, view);
            assert_eq!(
                saved.for_contest(LABEL, false).ready_for(&Choice::Abstain),
                Readiness::Last
            );
        }
    }

    #[test]
    fn failed_history_is_unread_and_never_grants_another_vote() {
        let mut view = history_for_display(Err("offline".into()));
        view.has_key = true;
        assert_eq!(
            view.for_contest("alice", false).ready_for(&Choice::Lock),
            Readiness::Unread
        );
        view.unresolved.insert("alice".into());
        assert_eq!(
            view.for_contest("alice", false).ready_for(&Choice::Lock),
            Readiness::Unclear
        );
    }

    #[tokio::test]
    async fn voting_history_discards_an_empty_reply_after_lock_and_a_closed_store_read() {
        let (sender, changed) = watch::channel(());
        sender.send_replace(());
        let (out, events) = std::sync::mpsc::channel();
        let empty_read = |_, _, _| std::future::ready(None);
        read_nodes(Vec::new(), true, 1, changed, &out, empty_read).await;
        assert!(events.try_recv().is_err());
        let nodes = vec![("node".to_owned(), [0; 20], VotingKeySource::Typed)];
        read_nodes(nodes, true, 2, sender.subscribe(), &out, empty_read).await;
        assert!(events.try_recv().is_err());
        read_nodes(Vec::new(), false, 3, sender.subscribe(), &out, empty_read).await;
        assert!(events.try_recv().is_err());
        read_nodes(Vec::new(), true, 3, sender.subscribe(), &out, empty_read).await;
        assert!(matches!(
            events.try_recv(),
            Ok(Event::NodeVotesRead {
                ask: 3,
                node: None,
                read: 0,
                total: 0,
                ..
            })
        ));
    }

    #[tokio::test]
    async fn three_voting_nodes_read_four_names_in_three_streams() {
        let (_hold, lock) = watch::channel(());
        let (out, events) = std::sync::mpsc::channel();
        let calls = std::cell::Cell::new(0);
        let nodes = (0..3)
            .map(|i| (format!("node{i}"), [i; 20], VotingKeySource::Typed))
            .collect();
        read_nodes(nodes, true, 1, lock, &out, |_, _, _| async {
            calls.set(calls.get() + 1);
            let votes = (0..4)
                .map(|i| (format!("name{i}"), (Choice::Lock, 1)))
                .collect();
            Some(evolite_api::voting::VotesByNode {
                votes,
                read: true,
                allowed: 3,
                ..Default::default()
            })
        })
        .await;
        assert_eq!(calls.get(), 3);
        let results: Vec<_> = events.try_iter().collect();
        assert_eq!(results.len(), 3);
        for (i, event) in results.into_iter().enumerate() {
            let Event::NodeVotesRead {
                read, total, votes, ..
            } = event
            else {
                panic!("expected node read")
            };
            assert_eq!((read, total, votes.votes.len()), (i + 1, 3, 4));
        }
    }

    #[tokio::test]
    async fn lock_during_a_vote_preserves_sent_and_stops_the_remaining_nodes() {
        let (lock, locked) = watch::channel(());
        let nodes: Vec<String> = ["first", "second", "third"]
            .into_iter()
            .map(str::to_owned)
            .collect();
        let keys = nodes.iter().map(|n| (n.clone(), ())).collect();
        let mut results = Vec::new();
        run_nodes(
            nodes,
            keys,
            locked,
            |node, _, attempted| {
                let lock = &lock;
                async move {
                    if node == "first" {
                        return Outcome::Counted;
                    }
                    assert_eq!(node, "second");
                    attempted.store(true, Ordering::SeqCst);
                    lock.send_replace(());
                    std::future::pending().await
                }
            },
            |_, outcome| results.push(outcome),
        )
        .await;
        assert_eq!(
            results,
            [
                Outcome::Counted,
                Outcome::Unclear,
                Outcome::NotSent(NotSent::Locked)
            ]
        );
    }
    async fn next(events: &Receiver<Event>) -> Event {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let Ok(event) = events.try_recv() {
                    return event;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap()
    }

    fn node(hash: [u8; 20]) -> Masternode {
        Masternode {
            pro_tx: NODE.into(),
            kind: MasternodeKind::Regular,
            service: None,
            status: MasternodeStatus::Active,
            payout: None,
            collateral: None,
            last_reward: LastReward::Unknown,
            voting_only: false,
            voting_key: Some(hash),
            can_vote: SOURCE,
            share: None,
        }
    }

    #[tokio::test]
    async fn offline_dispatch_voting_jobs_return_to_the_requested_node_and_window() {
        let mut core = crate::real::tests::core_with_vault("voting-commands", "pw");
        core.unlock(&Password::new("pw".into())).await.unwrap();
        crate::real::tests::stop_offline_discovery(&core);
        let keys = core.unlocked.as_ref().unwrap().keys.as_ref().unwrap();
        let signer = phrase_voting_key(keys, crate::network::dash(), 0).unwrap();
        let (out, events) = std::sync::mpsc::channel();
        core.out = out;
        let mut other = node([9; 20]);
        other.pro_tx = "ab".repeat(32);
        core.masternodes = Some(((Some(100), 1), vec![other, node(signer.hash)]));
        let owner = Identifier::from([5; 32]).to_string(Encoding::Base58);
        let (cancel, cancelled) = evolite_api::read_cancellation::channel();
        let commands = [
            Command::Vote {
                ask: 51,
                contest: LABEL.into(),
                choice: Choice::Lock,
                nodes: vec![NODE.into()],
                last_ok: false,
                password: Password::new("pw".into()),
            },
            Command::ReadVotingContests { ask: 52 },
            Command::ReadNodeVotes {
                ask: 53,
                nodes: Some(vec![NODE.into()]),
            },
            Command::ReadContenderLink {
                ask: 54,
                owner: owner.clone(),
                label: LABEL.into(),
            },
            Command::ReadMasternodeRewards {
                ask: 55,
                pro_tx: NODE.into(),
                retry_failed_scan: false,
                cancelled,
            },
            Command::ReadProposals {
                ask: 56,
                ended: true,
                after: Some("cursor".into()),
                refresh: true,
            },
            Command::ReadProposalVotes {
                ask: 57,
                proposal_id: "poll".into(),
                closed: false,
            },
        ];
        for (index, command) in commands.into_iter().enumerate() {
            assert!(matches!(core.handle(command).await, (None, false)));
            match (index, next(&events).await) {
                (
                    0,
                    Event::VoteOutcome {
                        ask: 51,
                        node,
                        outcome: Outcome::NotSent(NotSent::Readiness(Readiness::Unread)),
                    },
                ) => assert_eq!(node, NODE),
                (
                    1,
                    Event::VotingContestsRead {
                        ask: 52,
                        contests,
                        partial: true,
                    },
                ) => assert!(contests.is_empty()),
                (
                    2,
                    Event::NodeVotesRead {
                        ask: 53,
                        node: Some(node),
                        votes,
                        total: 1,
                        read: 1,
                    },
                ) => {
                    assert_eq!(node, NODE);
                    assert!(votes.has_key && !votes.read);
                    assert!(
                        votes.votes.is_empty()
                            && votes.results.is_empty()
                            && votes.unresolved.is_empty()
                    );
                }
                (
                    3,
                    Event::ContenderLinkRead {
                        ask: 54,
                        owner: got,
                        link: ContenderLink::Unread,
                    },
                ) => assert_eq!(got, owner),
                (
                    4,
                    Event::MasternodeRewards {
                        ask: 55,
                        pro_tx,
                        result: Err(CoreError::NotSynced),
                    },
                ) => assert_eq!(pro_tx, NODE),
                (
                    5,
                    Event::Proposals {
                        ask: 56,
                        ended: true,
                        after: Some(after),
                        retries,
                        result: Err(CoreError::NotAvailable(_)),
                    },
                ) => assert!(after == "cursor" && retries.is_empty()),
                (
                    6,
                    Event::ProposalVotes {
                        ask: 57,
                        result: Err(CoreError::NotAvailable(_)),
                    },
                ) => {}
                (n, event) => panic!("unexpected answer to command {n}: {event:?}"),
            }
            assert!(events.try_recv().is_err());
            assert!(core.unlocked.is_some() && !core.chain.store_open());
            assert!(
                core.voting
                    .lock()
                    .unwrap()
                    .as_ref()
                    .unwrap()
                    .pending_nodes()
                    .is_empty()
            );
            assert_eq!(core.chain.proof_reads.load(Ordering::Relaxed), 0);
            assert_eq!(core.chain.starts.load(Ordering::Relaxed), 0);
            assert_eq!(core.journal.count(), 0);
            assert!(!core.paths.voting.exists());
            assert!(!core.paths.masternode_rewards.exists());
        }
        drop(cancel);
    }

    #[tokio::test]
    async fn offline_vote_start_uses_the_matching_signer_and_emits_each_result_once() {
        let mut core = crate::real::tests::core_with_vault("vote-dispatch", "pw");
        let password = || Password::new("pw".into());
        core.unlock(&password()).await.unwrap();
        let keys = core.unlocked.as_ref().unwrap().keys.as_ref().unwrap();
        let signer = phrase_voting_key(keys, crate::network::dash(), 0).unwrap();
        core.masternodes = Some(((Some(100), 1), vec![node(signer.hash)]));
        core.voting = open_batch(&core).store;
        let (out, events) = std::sync::mpsc::channel();
        core.out = out;
        let other = "ab".repeat(32);
        core.start_vote(
            81,
            LABEL.into(),
            Choice::Lock,
            vec![NODE.into(), other.clone()],
            false,
            password(),
        )
        .await;
        for (expected, reason) in [
            (NODE, NotSent::Readiness(Readiness::Unread)),
            (other.as_str(), NotSent::MissingNode),
        ] {
            let Event::VoteOutcome {
                ask: 81,
                node,
                outcome,
            } = next(&events).await
            else {
                panic!("unexpected batch response")
            };
            assert_eq!(node, expected);
            assert_eq!(outcome, Outcome::NotSent(reason));
        }
        assert!(events.try_recv().is_err());
        assert!(
            core.voting
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .pending_nodes()
                .is_empty()
        );
        assert_eq!(core.chain.proof_reads.load(Ordering::Relaxed), 0);
    }

    #[tokio::test]
    async fn offline_vote_failed_settlement_rechecks_original_node_after_restart() {
        let mut core = crate::real::tests::core_with_vault("vote-receipt-failure", "pw");
        let (out, events) = std::sync::mpsc::channel();
        core.out = out;
        let batch = open_batch(&core);
        let signer = signer();
        let path = core.paths.voting.clone();
        let saved = path.with_extension("before-settlement");
        let attempted = AtomicBool::new(false);
        let submit = async {
            assert!(attempted.load(Ordering::SeqCst));
            std::fs::rename(&path, &saved).unwrap();
            std::fs::create_dir(&path).unwrap();
            Outcome::Counted
        };
        let outcome = batch
            .cast(
                NODE,
                &signer,
                &attempted,
                ready(Ok(history(1))),
                ready(Ok((9, vec![8, 9], submit))),
            )
            .await;
        assert_eq!(outcome, Outcome::Unclear);
        let pending = batch
            .store
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .pending(NODE, LABEL)
            .unwrap()
            .clone();
        assert_eq!(pending.choice, "lock");
        assert_eq!(stored_choice(&Choice::Abstain), "abstain");
        assert_eq!(stored_choice(&Choice::For("owner".into())), "for:owner");
        std::fs::remove_dir(&path).unwrap();
        std::fs::rename(&saved, &path).unwrap();
        drop(batch);
        core.voting = open_batch(&core).store;
        let mut replacement = node([19; 20]);
        replacement.pro_tx = "ab".repeat(32);
        let other = replacement.pro_tx.clone();
        core.masternodes = Some(((Some(110), 1), vec![replacement]));
        let mut foreign = pending.clone();
        foreign.pro_tx = other.clone();
        assert!(!persist_result(&core.voting, &foreign, &Outcome::Counted));
        core.recheck_pending_votes();
        let Event::NodeVotesRead {
            ask: 0,
            node: Some(id),
            votes,
            total: 1,
            read: 1,
        } = next(&events).await
        else {
            panic!("expected the original pending node")
        };
        assert_eq!(id, NODE);
        assert!(!votes.read && !votes.has_key);
        assert!(votes.unresolved.contains(LABEL) && votes.results.is_empty());
        RECHECK.sync_scope((pending.clone(), Outcome::Rejected { code: 40304 }), || {
            core.recheck_pending_votes()
        });
        let Event::NodeVotesRead {
            ask: 0,
            node: Some(id),
            votes,
            total: 1,
            read: 1,
        } = next(&events).await
        else {
            panic!("expected a receipt on the original node")
        };
        use sha2::{Digest, Sha256};
        let receipt: (String, [u8; 32]) = (
            LABEL.to_owned(),
            Sha256::digest(&pending.signed_transition).into(),
        );
        assert_eq!(id, NODE);
        assert!(votes.unresolved.is_empty());
        assert_eq!(
            votes.results,
            std::collections::BTreeMap::from([(receipt.clone(), 40304)])
        );
        core.voting = open_batch(&core).store;
        assert!(
            !persist_result(&core.voting, &pending, &Outcome::Counted),
            "late conflicting answer"
        );
        core.recheck_pending_votes();
        core.read_node_votes(93, None);
        for id in [NODE, &other] {
            let Event::NodeVotesRead {
                ask: 93,
                node: Some(got),
                votes,
                total: 2,
                ..
            } = next(&events).await
            else {
                panic!("unexpected vote reply")
            };
            assert_eq!(got, id);
            assert!(votes.unresolved.is_empty());
            if id == NODE {
                assert_eq!(
                    votes.results,
                    std::collections::BTreeMap::from([(receipt.clone(), 40304)])
                );
            } else {
                assert!(votes.results.is_empty());
            }
        }
        assert!(events.try_recv().is_err());
    }
}

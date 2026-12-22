//! A poll vote shares the DPNS voting lock, signer and encrypted attempt journal.
//! The journal key is outside the DPNS label alphabet. Only a proved answer or
//! execution of the recorded transition releases its reservation.
use super::*;
use crate::real::ops::proposals::gate;
use evolite_api::features::Feature;
use evolite_api::proposals::{Answer, Node};
use evolite_chain::proposal_vote::{
    YesNoAbstainVoteChoice as ChoiceOnChain, platform_choice, vote_settled,
};

fn label(id: &str) -> String {
    format!("poll:{id}")
}

fn answer(value: &str) -> Option<Answer> {
    Some(match value {
        "yes" => Answer::Yes,
        "no" => Answer::No,
        "abstain" => Answer::Abstain,
        _ => return None,
    })
}

fn watch(record: &PendingVote) -> Option<sent::Watch> {
    let choice = answer(&record.choice)?;
    Some(sent::Watch::YesNoVote {
        proposal_id: record.label.strip_prefix("poll:")?.into(),
        pro_tx_hash: record.pro_tx.clone(),
        choice,
    })
}

struct Poll {
    id: String,
    chain: Arc<Chain>,
    store: Store,
}

/// After closure the node answer may have been discarded. Its absence cannot
/// decide whether this attempt was counted, even on a successful read.
async fn resolve(
    store: &Store,
    record: &PendingVote,
    proved: Option<ChoiceOnChain>,
    choice: Answer,
    execution: impl std::future::Future<Output = Outcome>,
) -> Option<Outcome> {
    let outcome = if vote_settled(proved, platform_choice(choice)) {
        Outcome::Counted
    } else {
        execution.await
    };
    persist_result(store, record, &outcome).then_some(outcome)
}

impl Poll {
    async fn read(&self, node: &str) -> Node {
        let pending = self
            .store
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .and_then(|store| store.pending(node, &label(&self.id)).cloned());
        let reply = self.chain.proposal_answer(node, &self.id).await;
        let mut row = Node {
            pro_tx: node.into(),
            current: None,
            left: 0,
            used: 0,
            pending: None,
            receipt: None,
            read: reply.is_ok(),
        };
        let proved = reply.ok().and_then(|(answer, limit)| {
            row.used = answer.map_or(0, |v| v.times_voted);
            row.left = limit.saturating_sub(row.used);
            answer.map(|v| v.choice)
        });
        row.current = proved.map(|v| match v {
            ChoiceOnChain::Yes => Answer::Yes,
            ChoiceOnChain::No => Answer::No,
            ChoiceOnChain::Abstain => Answer::Abstain,
        });
        if let Some(record) = pending {
            let Some(sent::Watch::YesNoVote {
                proposal_id,
                pro_tx_hash,
                choice,
            }) = watch(&record)
            else {
                row.read = false;
                return row;
            };
            if proposal_id != self.id || pro_tx_hash != node {
                row.read = false;
                return row;
            }
            match resolve(
                &self.store,
                &record,
                proved,
                choice,
                self.chain.pending_vote_outcome(&record),
            )
            .await
            {
                None => row.pending = Some(choice),
                Some(Outcome::Counted) if row.current != Some(choice) => row.read = false,
                _ => {}
            }
        }
        if let Some(store) = self
            .store
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
        {
            let key = label(&self.id);
            row.receipt = store
                .poll_receipt(node, &key)
                .and_then(|(choice, code)| Some((answer(choice)?, code)));
            if let Some(pending) = store.pending(node, &key) {
                row.pending = answer(&pending.choice);
            }
        }
        row
    }

    async fn cast(
        &self,
        node: &str,
        signer: (VotingKey, VotingKeySource),
        choice: Answer,
        last_ok: bool,
        attempted: &AtomicBool,
    ) -> Outcome {
        let row = self.read(node).await;
        if !row.selectable(choice) {
            let reason = if row.pending.is_some() {
                Readiness::Unclear
            } else if !row.read {
                Readiness::Unread
            } else if row.left == 0 {
                Readiness::NoVotesLeft
            } else {
                Readiness::SameChoice
            };
            return Outcome::NotSent(NotSent::Readiness(reason));
        }
        if row.left == 1 && !last_ok {
            return Outcome::NotSent(NotSent::LastConfirmation);
        }
        let (key, source) = signer;
        let Ok(signed) = self
            .chain
            .prepare_proposal_vote(&self.id, choice, node, &key)
            .await
        else {
            return Outcome::NotSent(NotSent::Preparation);
        };
        let record = PendingVote {
            pro_tx: node.into(),
            label: label(&self.id),
            voter_hash: key.hash,
            choice: match choice {
                Answer::Yes => "yes",
                Answer::No => "no",
                Answer::Abstain => "abstain",
            }
            .into(),
            used: row.used,
            nonce: signed.nonce,
            signed_transition: signed.bytes.clone(),
        };
        {
            let mut held = self.store.lock().unwrap_or_else(|e| e.into_inner());
            let Some(store) = held.as_mut() else {
                return Outcome::NotSent(NotSent::Locked);
            };
            if source == VotingKeySource::Typed && !store.has_key(&key.hash) {
                return Outcome::NotSent(NotSent::Readiness(Readiness::NoKey));
            }
            match store.reserve(record.clone()) {
                Ok(true) => {}
                Ok(false) => return Outcome::NotSent(NotSent::Readiness(Readiness::Unclear)),
                Err(_) => return Outcome::NotSent(NotSent::Storage),
            }
        }
        attempted.store(true, Ordering::SeqCst);
        let mut outcome = signed.submit().await;
        if outcome != Outcome::Counted
            && let Ok((answer, _)) = self.chain.proposal_answer(node, &self.id).await
            && vote_settled(answer.map(|v| v.choice), platform_choice(choice))
        {
            outcome = Outcome::Counted;
        }
        if persist_result(&self.store, &record, &outcome) {
            outcome
        } else {
            Outcome::Unclear
        }
    }
}

impl Real {
    fn poll(&self, id: String) -> Poll {
        Poll {
            id,
            chain: self.chain.clone(),
            store: self.voting.clone(),
        }
    }

    pub(super) fn recheck_pending_polls(&self) {
        let pending = self
            .voting
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|s| s.pending_polls())
            .unwrap_or_default();
        if pending.is_empty() {
            return;
        }
        let locked = self.vote_lock.subscribe();
        let chain = self.chain.clone();
        let store = self.voting.clone();
        let pages = self.proposal_pages.clone();
        tokio::spawn(async move {
            if gate(&chain, Feature::Proposals).await.is_err() {
                return;
            }
            for (id, node) in pending {
                if locked.has_changed().unwrap_or(true) {
                    return;
                }
                let poll = Poll {
                    id,
                    chain: chain.clone(),
                    store: store.clone(),
                };
                poll.read(&node).await;
            }
            pages.clear();
        });
    }

    pub(in crate::real) fn read_proposal_votes(&self, ask: u64, id: String, closed: bool) {
        let mut nodes: std::collections::BTreeSet<_> = self
            .masternodes
            .iter()
            .flat_map(|(_, nodes)| nodes)
            .filter(|n| !closed && n.can_vote != VotingKeySource::No)
            .map(|n| n.pro_tx.clone())
            .collect();
        if let Some(store) = self
            .voting
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
        {
            nodes.extend(store.poll_nodes(&label(&id)));
        }
        let poll = self.poll(id);
        let locked = self.vote_lock.subscribe();
        self.answer_later("task:proposal_votes", async move {
            let result = async {
                gate(&poll.chain, Feature::Proposals).await?;
                let mut rows = Vec::new();
                for node in nodes {
                    if locked.has_changed().unwrap_or(true) {
                        return Err(CoreError::NotAvailable(tr!("The wallet is locked").into()));
                    }
                    rows.push(poll.read(&node).await);
                }
                Ok(rows)
            }
            .await;
            Event::ProposalVotes { ask, result }
        });
    }

    pub(in crate::real) async fn start_proposal_vote(
        &mut self,
        id: String,
        choice: Answer,
        nodes: Vec<String>,
        last_ok: bool,
        password: Option<&Password>,
    ) -> Result<(), CoreError> {
        let password =
            password.ok_or_else(|| CoreError::NotAvailable(crate::PASSWORD_NEEDED.into()))?;
        if nodes.is_empty() || nodes.iter().collect::<HashSet<_>>().len() != nodes.len() {
            return Err(CoreError::NotAvailable(tr!("Select voting nodes").into()));
        }
        let locked = self.vote_lock.subscribe();
        let permit = self
            .vote_batch
            .clone()
            .try_lock_owned()
            .map_err(|_| super::super::identity_keys::identity_busy())?;
        let signers = self.voting_signers(password, &nodes).await?;
        let poll = self.poll(id);
        let ask = self.spend_ask;
        let out = self.out.clone();
        let pages = self.proposal_pages.clone();
        self.answer_later("task:proposal_vote", async move {
            let _guard = permit;
            let result = async {
                gate(&poll.chain, Feature::Proposals).await?;
                run_nodes(
                    nodes,
                    signers,
                    locked,
                    |node, key, attempted| {
                        let poll = &poll;
                        async move { poll.cast(&node, key, choice, last_ok, &attempted).await }
                    },
                    |node, outcome| {
                        let _ = out.send(Event::ProposalOutcome { ask, node, outcome });
                    },
                )
                .await;
                pages.clear();
                Ok(())
            }
            .await;
            Event::Done {
                what: DoneWhat::ProposalVote,
                ask,
                result,
            }
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn proposal_closed_without_an_answer_keeps_the_attempt_until_late_proof() {
        use evolite_local::voting::VotingKeys;
        let core = crate::real::tests::core_with_vault("poll-restart", "pw");
        let open = || VotingKeys::open(core.paths.voting.clone(), &[7; 64], "w1");
        let vote = PendingVote {
            pro_tx: "node".into(),
            label: label("closed"),
            voter_hash: [1; 20],
            choice: "yes".into(),
            used: 4,
            nonce: 6,
            signed_transition: vec![4, 5],
        };
        let mut keys = open();
        assert_eq!(keys.reserve(vote.clone()), Ok(true));
        drop(keys);
        let store: Store = Arc::new(std::sync::Mutex::new(Some(open())));
        assert_eq!(
            open().pending_polls(),
            vec![("closed".into(), "node".into())]
        );
        assert_eq!(
            resolve(&store, &vote, None, Answer::Yes, async { Outcome::Unclear }).await,
            None
        );
        assert_eq!(open().reserve(vote.clone()), Ok(false));
        assert_eq!(
            resolve(&store, &vote, None, Answer::Yes, async { Outcome::Counted }).await,
            Some(Outcome::Counted)
        );
        drop(store);
        let keys = open();
        assert!(keys.pending_polls().is_empty());
        assert_eq!(keys.poll_receipt("node", &vote.label), Some(("yes", 0)));
        assert_eq!(
            keys.poll_nodes(&vote.label).collect::<Vec<_>>(),
            vec!["node"]
        );
    }

    #[test]
    fn proposal_watch_binds_the_answer_to_the_recorded_node_and_poll() {
        let mut record = PendingVote {
            pro_tx: "node".into(),
            label: label("poll-id"),
            voter_hash: [0; 20],
            choice: "abstain".into(),
            used: 1,
            nonce: 2,
            signed_transition: vec![0],
        };
        assert!(matches!(watch(&record),Some(sent::Watch::YesNoVote {
            proposal_id, pro_tx_hash, choice:Answer::Abstain
        }) if proposal_id=="poll-id" && pro_tx_hash=="node"));
        record.label = "dpns".into();
        assert!(watch(&record).is_none());
    }
}

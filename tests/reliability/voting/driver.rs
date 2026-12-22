//! Loaded only as a child of governance::vote_service::tests. Reuse its
//! synthetic two-voter fixture. No visibility change to the live service.
#[path = "guards.rs"]
mod guards;
#[path = "peers.rs"]
mod peers;

use super::*;
use crate::governance::store::OutpointRecord;
use evolite_api::BudgetVoteStatus;
use evolite_gov::GovernanceObject;
use peers::Remotes;
use std::{fs, path::Path};

// One block before the testnet cutoff for superblock 40,008.
const OPEN_TIP: Tip = Tip {
    height: 39_999,
    ..TIP
};

fn eligible_fixture() -> (Index, Vec<Masternode>, Signers) {
    let (mut index, nodes, signers) = voters();
    index.tip = OPEN_TIP;
    (index, nodes, signers)
}

fn proposal() -> GovernanceObject {
    // Delivery reads the wall clock for received_at. Keep expiry well beyond
    // that clock. The deadline tests below use the original fixed window.
    let mut object = candidate(1);
    object.data = String::from_utf8(object.data)
        .unwrap()
        .replace("\"end_epoch\":20000", "\"end_epoch\":4000000000")
        .into_bytes();
    object
}

fn cache(store: &Store, index: &Index, at: i64) {
    let rows: Vec<_> = index
        .members
        .iter()
        .map(|member| OutpointRecord {
            outpoint: member.outpoint.unwrap(),
            pro_tx_hash: member.pro_tx_hash,
            voting_key_id: member.voting_key_id,
            operator_key: member.operator_key,
            is_evonode: member.is_evonode,
            active: member.active,
            checked_height: index.tip.height,
        })
        .collect();
    store.set_tip(index.tip.height, index.tip.hash).unwrap();
    store.replace_outpoints(index.tip.hash, &rows).unwrap();
    store.finish_sync(index.tip.hash, at).unwrap();
}

// A new process has no plan or signers. Supply the two public wallet rows
// in reverse order to prevent matching a receipt by vector position.
fn reopen(store: &Store) -> (Index, Vec<Masternode>) {
    let mut entries = store.outpoints(OPEN_TIP.hash).unwrap();
    entries.sort_by_key(|r| std::cmp::Reverse(r.pro_tx_hash));
    assert_eq!(entries.len(), 2);
    let mut nodes = Vec::new();
    let mut members = Vec::new();
    for row in entries {
        members.push(Member {
            pro_tx_hash: row.pro_tx_hash,
            voting_key_id: row.voting_key_id,
            operator_key: row.operator_key,
            active: row.active,
            is_evonode: row.is_evonode,
            outpoint: Some(row.outpoint),
            endpoint: None,
        });
        nodes.push(Masternode {
            pro_tx: display(row.pro_tx_hash),
            kind: if row.is_evonode {
                MasternodeKind::Evonode
            } else {
                MasternodeKind::Regular
            },
            service: None,
            status: MasternodeStatus::Active,
            payout: None,
            collateral: None,
            last_reward: LastReward::Unknown,
            voting_only: true,
            voting_key: Some(row.voting_key_id),
            can_vote: VotingKeySource::No,
            share: None,
        });
    }
    (Index::new(OPEN_TIP, members).unwrap(), nodes)
}

impl GovernanceService {
    pub(crate) async fn exercise_vote_phase(
        &mut self,
        root: &Path,
        phase: &str,
        barrier: impl Fn(),
    ) {
        let chain = Chain::default();
        let hash = proposal().hash();
        if matches!(phase, "partial" | "interrupt") {
            self.send_fixture(root, &chain, || {
                if phase == "interrupt" {
                    barrier();
                }
            })
            .await;
            return;
        }

        let (index, nodes) = reopen(&self.store);
        let result = self
            .refresh(&chain, &nodes, Some(&display(hash)), true)
            .await;
        assert!(matches!(
            result,
            Err(CoreError::Budget(BudgetError::Syncing))
        ));
        assert!(self.snapshot().offline);
        assert!(
            self.snapshot()
                .my_nodes
                .iter()
                .all(|n| !n.active && !n.outpoint_proven)
        );
        let lost = matches!(phase, "unknown" | "recover_both" | "settled_both");
        let settled = matches!(phase, "settled_one" | "settled_both");
        let accepted = u8::from(!lost);
        self.check_rows(root, accepted, [!lost || settled, settled]);
        assert!(matches!(
            self.cast_vote(&chain, &nodes, "expired", Signers::new())
                .await,
            Err(CoreError::Budget(BudgetError::Changed))
        ));
        if settled || matches!(phase, "offline" | "unknown") {
            let ids: Vec<_> = nodes.iter().map(|n| n.pro_tx.clone()).collect();
            assert!(matches!(
                self.prepare_vote(&chain, &nodes, &display(hash), BudgetOutcome::No, &ids)
                    .await,
                Err(CoreError::Budget(BudgetError::Syncing))
            ));
            let _tip = outpoints::script_tips([Some(OPEN_TIP)]);
            self.check_pending(&chain, &index, hash).await.unwrap();
            self.check_rows(root, accepted, [!lost || settled, settled]);
            return;
        }

        let bodies = [
            fs::read(root.join("first.vote")).unwrap(),
            fs::read(root.join("second.vote")).unwrap(),
        ];
        let peers = Remotes::attach(self).await;
        let anchor = if phase == "changed_tip" {
            Tip {
                hash: [9; 32],
                ..OPEN_TIP
            }
        } else {
            OPEN_TIP
        };
        let _tip = outpoints::script_tips([Some(anchor)]);
        let client = async {
            let result = self.check_pending(&chain, &index, hash).await;
            self.session.peers.clear();
            result
        };
        let (result, ()) = tokio::join!(client, peers.reconcile(bodies, lost, phase == "bad_echo"));
        if phase == "changed_tip" {
            assert!(matches!(
                result,
                Err(CoreError::Budget(BudgetError::Changed))
            ));
        } else {
            result.unwrap();
        }
        if phase == "recover_one" {
            barrier();
        }
        self.update_tally(&index, hash, OPEN_TIP.time).unwrap();
        match phase {
            "changed_tip" | "bad_echo" => self.check_rows(root, 1, [true, false]),
            "recover_one" | "recover_both" => self.check_rows(root, accepted, [true, true]),
            _ => panic!("unknown recovery phase"),
        }
    }

    async fn send_fixture(&mut self, root: &Path, chain: &Chain, interrupt: impl FnOnce()) {
        let (index, nodes, signers) = eligible_fixture();
        let object = proposal();
        let hash = object.hash();
        cache(&self.store, &index, OPEN_TIP.time);
        self.store
            .save_object(&object, 4_000_000_000, OPEN_TIP.time)
            .unwrap();
        assert!(matches!(
            self.refresh(chain, &nodes, None, false).await,
            Err(CoreError::Budget(BudgetError::Syncing))
        ));
        let mut ballot = ballot(&self.store, &index, &nodes);
        ballot.proposal = hash;
        let ids: Vec<_> = nodes.iter().map(|n| n.pro_tx.clone()).collect();
        let reviewed = Plan::new(Selection {
            tip: OPEN_TIP,
            proposal: hash,
            collateral: object.collateral_hash,
            outcome: BudgetOutcome::Abstain,
            voters: ballot.voters(&ids).unwrap(),
        })
        .unwrap();
        let token = reviewed.token.clone();
        self.plan = Some(reviewed);
        let reviewed = self.take_plan(&token).unwrap();
        let ready = ProofReady::checked(index, true, Some(OPEN_TIP)).unwrap();
        let (index, votes) = ready
            .sign_batch(NETWORK, &reviewed.selection, signers, OPEN_TIP.time)
            .unwrap();
        assert_eq!(votes.len(), 2);
        let peers = Remotes::attach(self).await;
        let mut members = index.members.clone();
        for (i, endpoint) in self.session.announce_endpoints().into_iter().enumerate() {
            members.push(Member {
                pro_tx_hash: [10 + i as u8; 32],
                endpoint: Some(endpoint),
                outpoint: None,
                ..index.members[0].clone()
            });
        }
        let sources = Index::new(OPEN_TIP, members).unwrap();
        let tags = announce_ids(&sources, &self.session, hash).unwrap();
        self.store
            .record_own_votes(&self.wallet_id, &votes, OPEN_TIP.time, &tags)
            .unwrap();
        let _tip = outpoints::script_tips([Some(OPEN_TIP)]);
        let client = async {
            let result = self
                .deliver(chain, &index, &reviewed.selection, &votes)
                .await;
            self.session.peers.clear();
            result.unwrap()
        };
        let (casts, ()) = tokio::join!(client, peers.receive_batch(root, &votes, interrupt));
        assert_eq!(casts.len(), 2);
        for (i, cast) in casts.iter().enumerate() {
            assert!(
                cast.pro_tx == nodes[i].pro_tx && cast.vote_hash == display(votes[i].vote_hash())
            );
            assert_eq!(cast.outcome, BudgetOutcome::Abstain);
            assert_eq!(cast.error, None);
            assert_eq!(
                (cast.accepted_peers, cast.confirmed_peers),
                (1, u8::from(i == 0))
            );
            assert_eq!(
                cast.status,
                if i == 0 {
                    BudgetVoteStatus::Confirmed
                } else {
                    BudgetVoteStatus::Sent
                }
            );
        }
        assert!(matches!(
            self.cast_vote(chain, &nodes, &token, Signers::new()).await,
            Err(CoreError::Budget(BudgetError::Changed))
        ));
        self.check_rows(root, 1, [true, false]);
    }

    fn check_rows(&self, root: &Path, accepted: u8, confirmed: [bool; 2]) {
        let view = self.snapshot();
        assert_eq!(view.proposals.len(), 1);
        assert_eq!(view.my_votes.len(), 2);
        assert_eq!(
            self.has_pending_votes().unwrap(),
            !confirmed.iter().all(|v| *v),
            "partial receipts must not close reconciliation"
        );
        let mut weight = 0;
        for (i, name) in ["first.vote", "second.vote"].iter().enumerate() {
            let vote = GovernanceVote::decode(&fs::read(root.join(name)).unwrap()).unwrap();
            let id = display([1 + i as u8; 32]);
            let row = view.my_votes.iter().find(|r| r.pro_tx == id).unwrap();
            assert!(
                row.proposal == display(proposal().hash())
                    && row.vote_hash == display(vote.vote_hash())
            );
            assert_eq!(row.outcome, BudgetOutcome::Abstain);
            assert_eq!((row.time, row.next_change_at), (10_000, 13_600));
            assert_eq!(
                (row.accepted_peers, row.confirmed_peers),
                (accepted, u8::from(confirmed[i]))
            );
            let expected = if confirmed[i] {
                weight += [1, 4][i];
                BudgetVoteStatus::Confirmed
            } else if accepted == 0 {
                BudgetVoteStatus::Pending
            } else {
                BudgetVoteStatus::Sent
            };
            assert_eq!(row.status, expected);
        }
        let row = &view.proposals[0];
        let summary = row.my_vote.unwrap();
        assert_eq!(
            (summary.confirmed_weight, summary.pending_weight),
            (weight, 5 - weight)
        );
        assert_eq!(
            (row.tally.yes, row.tally.no, row.tally.abstain),
            (0, 0, weight)
        );
    }
}

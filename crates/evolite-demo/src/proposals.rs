//! FEAT-0069 in the demo: three masternode proposals — one open, one passed, one closed without
//! its turnout — off below Platform protocol 15, as the real core answers.

use evolite_api::proposals::{Proposal, ProposalState, ProposalsPage};
use evolite_api::{CoreError, Network, Timestamp};

const DAY: Timestamp = 24 * 60 * 60;

/// A page of the demo's proposals: the open ones, or the closed ones; there is one page.
pub(crate) fn page(
    network: Network,
    protocol: Option<u32>,
    ended: bool,
    after: Option<&str>,
    now: Timestamp,
) -> Result<ProposalsPage, CoreError> {
    use evolite_api::features::{Feature, PROTOCOL_15, active};
    if !active(Feature::Proposals, network, protocol) {
        return Err(CoreError::NotAvailable(format!(
            tr!(
                "The network has not moved to Dash Platform protocol {} yet. This will appear by itself."
            ),
            PROTOCOL_15
        )));
    }
    let items = if after.is_some() {
        Vec::new()
    } else {
        all(now)
            .into_iter()
            .filter(|p| matches!(p.state, ProposalState::Open { .. }) != ended)
            .collect()
    };
    Ok(ProposalsPage {
        items,
        next: None,
        read_at: now,
    })
}

fn all(now: Timestamp) -> Vec<Proposal> {
    vec![
        Proposal {
            id: "7pQkV2nR8sT4wX6yZ9aB3cD5eF7gH1jK2mN4pQ6rS8tU".into(),
            title: "Raise the evonode count on testnet to 120".into(),
            description: "More evonodes would let Platform take more load during the beta. \
                          Answer yes if you would run one."
                .into(),
            url: Some("https://www.dash.org/forum/".into()),
            author: "@kestrel7".into(),
            pass_percent: 60,
            min_turnout_percent: 20,
            end_date: now + 9 * DAY,
            state: ProposalState::Open {
                yes: 412,
                no: 118,
                abstain: 37,
                total_estimate: Some(3_164),
            },
        },
        Proposal {
            id: "3hT9uV1wX5yZ7aB2cD4eF6gH8jK1mN3pQ5rS7tU9vW2x".into(),
            title: "Keep the 0.5 DASH fund for a question".into(),
            description: "The fund keeps the list free of noise. Answer yes to keep it.".into(),
            url: None,
            author: "@ozzieq31".into(),
            pass_percent: 50,
            min_turnout_percent: 10,
            end_date: now - 6 * DAY,
            state: ProposalState::Passed {
                yes: 980,
                no: 240,
                abstain: 60,
                required: 316,
            },
        },
        Proposal {
            id: "9kL2mN4pQ6rS8tU1vW3xY5zA7bC9dE2fG4hJ6kL8mN1p".into(),
            title: "Show the masternode count in every wallet".into(),
            description: "A number on the overview of every wallet.".into(),
            url: None,
            author: "5DmVq8wYrT3kZ7nB1cH4fJ6gL9pX2sA8eR3uQ5tW7yK".into(),
            pass_percent: 66,
            min_turnout_percent: 30,
            end_date: now - 20 * DAY,
            state: ProposalState::NoTurnout {
                yes: 400,
                no: 150,
                abstain: 90,
                required: 949,
            },
        },
    ]
}

use evolite_api::proposals::{Answer, Node, QUESTION_FUND, Question};
use evolite_api::{Activity, ActivityKind, Chain, MasternodeKind, Proof, VotingKeySource, Wallet};
use std::collections::BTreeMap;

#[derive(Default)]
pub(super) struct Session {
    questions: Vec<Proposal>,
    answers: BTreeMap<(String, String), Node>,
}

impl Session {
    fn ensure(&mut self, now: Timestamp) {
        if self.questions.is_empty() {
            self.questions = all(now);
        }
    }

    pub(super) fn page(
        &mut self,
        snap: &evolite_api::Snapshot,
        ended: bool,
        after: Option<&str>,
        now: Timestamp,
    ) -> Result<ProposalsPage, CoreError> {
        let mut result = page(snap.network, snap.platform_protocol, ended, after, now)?;
        self.ensure(now);
        if after.is_none() {
            result.items = self
                .questions
                .iter()
                .filter(|p| matches!(p.state, ProposalState::Open { .. }) != ended)
                .cloned()
                .collect();
        }
        Ok(result)
    }

    pub(super) fn rows(&self, wallet: &Wallet, id: &str) -> Vec<Node> {
        wallet
            .masternodes
            .iter()
            .filter(|m| m.can_vote != VotingKeySource::No)
            .map(|m| {
                self.answers
                    .get(&(id.into(), m.pro_tx.clone()))
                    .cloned()
                    .unwrap_or_else(|| Node {
                        pro_tx: m.pro_tx.clone(),
                        left: 5,
                        used: 0,
                        current: None,
                        pending: None,
                        receipt: None,
                        read: true,
                    })
            })
            .collect()
    }

    pub(super) fn cast(
        &mut self,
        wallet: &Wallet,
        id: &str,
        pro_tx: &str,
        choice: Answer,
        last_ok: bool,
        now: Timestamp,
    ) -> evolite_api::voting::Outcome {
        use evolite_api::voting::{NotSent, Outcome};
        let Some(mut row) = self
            .rows(wallet, id)
            .into_iter()
            .find(|r| r.pro_tx == pro_tx)
        else {
            return Outcome::NotSent(NotSent::MissingNode);
        };
        let Some(proposal) = self.questions.iter_mut().find(|p| p.id == id) else {
            return Outcome::NotSent(NotSent::InvalidChoice);
        };
        let ProposalState::Open {
            yes, no, abstain, ..
        } = &mut proposal.state
        else {
            return Outcome::NotSent(NotSent::InvalidChoice);
        };
        if proposal.end_date <= now || !row.selectable(choice) || row.left == 1 && !last_ok {
            return Outcome::NotSent(NotSent::InvalidChoice);
        }
        let weight = if wallet
            .masternodes
            .iter()
            .any(|m| m.pro_tx == pro_tx && m.kind == MasternodeKind::Evonode)
        {
            4
        } else {
            1
        };
        for (answer, tally) in [
            (Answer::Yes, yes),
            (Answer::No, no),
            (Answer::Abstain, abstain),
        ] {
            if row.current == Some(answer) {
                *tally = tally.saturating_sub(weight);
            }
            if choice == answer {
                *tally += weight;
            }
        }
        row.receipt = Some((choice, 0));
        row.current = Some(choice);
        row.left -= 1;
        row.used += 1;
        self.answers.insert((id.into(), pro_tx.into()), row);
        Outcome::Counted
    }

    pub(super) fn create(
        &mut self,
        wallet: &mut Wallet,
        question: Question,
        understood: bool,
        now: Timestamp,
    ) -> Result<(), CoreError> {
        let q = question.plain();
        if !understood || q.fault().is_some() {
            return Err(CoreError::BadAmount);
        }
        let fee = wallet.fees.document_write;
        let cost = QUESTION_FUND + fee;
        let identity = wallet.identity.as_ref().ok_or(CoreError::NotSynced)?;
        if wallet.balances.credits < cost {
            return Err(CoreError::NotEnough);
        }
        super::spend_selected_credits(
            &mut wallet.balances,
            &mut wallet.identities,
            Some(identity),
            cost,
        );
        self.ensure(now);
        let id = wallet.activity.iter().map(|a| a.id).max().unwrap_or(0) + 1;
        let kind = ActivityKind::ProposalCreated {
            title: q.title.clone(),
        };
        let (layers, flow) = evolite_common::layers::of(&kind, Chain::Platform);
        wallet.activity.insert(
            0,
            Activity {
                id,
                kind,
                chain: Chain::Platform,
                at: now,
                amount: -cost,
                proof: Proof::Proved,
                txid: None,
                fee: Some(fee),
                block: None,
                address: None,
                layers,
                flow,
                key: format!("demo:{id}"),
                note: None,
                rate: None,
                detail: None,
                tax_transfer: false,
            },
        );
        self.questions.insert(
            0,
            Proposal {
                id: format!("demo-poll-{id}"),
                author: identity.id.clone(),
                title: q.title,
                description: q.description,
                url: q.url,
                pass_percent: q.pass_percent,
                min_turnout_percent: q.min_turnout_percent,
                end_date: now + i64::from(q.ends_in_days) * DAY,
                state: ProposalState::Open {
                    yes: 0,
                    no: 0,
                    abstain: 0,
                    total_estimate: Some(3164),
                },
            },
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn proposal_vote_moves_weight_and_uses_one_attempt() {
        use crate::scenario::{Scenario, State, VotingFixture};
        use evolite_api::voting::Outcome;
        let snapshot = Scenario {
            state: &[State::Voting(VotingFixture::Contests)],
            ..Default::default()
        }
        .snapshot(0);
        let wallet = snapshot.wallet.unwrap();
        let mut demo = Session::default();
        demo.ensure(0);
        let id = demo.questions[0].id.clone();
        let node = wallet
            .masternodes
            .iter()
            .find(|m| m.kind == MasternodeKind::Evonode)
            .unwrap();
        assert_eq!(
            demo.cast(&wallet, &id, &node.pro_tx, Answer::No, false, 0),
            Outcome::Counted
        );
        assert_ne!(
            demo.cast(&wallet, &id, &node.pro_tx, Answer::No, false, 0),
            Outcome::Counted
        );
        assert_eq!(
            demo.cast(&wallet, &id, &node.pro_tx, Answer::Yes, false, 0),
            Outcome::Counted
        );
        assert!(matches!(
            demo.questions[0].state,
            ProposalState::Open {
                yes: 416,
                no: 118,
                ..
            }
        ));
        let end = demo.questions[0].end_date;
        assert_ne!(
            demo.cast(&wallet, &id, &node.pro_tx, Answer::No, true, end),
            Outcome::Counted
        );
        assert_eq!(
            demo.rows(&wallet, &id)
                .iter()
                .find(|r| r.pro_tx == node.pro_tx)
                .unwrap()
                .receipt,
            Some((Answer::Yes, 0))
        );
        assert_eq!(
            demo.rows(&wallet, &id)
                .iter()
                .find(|r| r.pro_tx == node.pro_tx)
                .unwrap()
                .left,
            3
        );
    }

    /// FEAT-0069 AC-T2 (core part): no proposals below protocol 15 or before it is known; on 15
    /// one open and two closed, one page each.
    #[test]
    fn the_demo_has_proposals_only_on_15() {
        for protocol in [None, Some(14)] {
            assert!(
                page(Network::Testnet, protocol, false, None, 0).is_err(),
                "{protocol:?}"
            );
        }
        let open = page(Network::Testnet, Some(15), false, None, 0).expect("open");
        assert_eq!(open.items.len(), 1);
        assert!(matches!(open.items[0].state, ProposalState::Open { .. }));
        let closed = page(Network::Testnet, Some(15), true, None, 0).expect("closed");
        assert_eq!(closed.items.len(), 2);
        assert!(closed.next.is_none());
        let after = page(Network::Testnet, Some(15), true, Some("x"), 0).expect("after");
        assert!(after.items.is_empty());
    }
}

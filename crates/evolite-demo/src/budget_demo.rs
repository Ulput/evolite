//! Deterministic testnet examples. Only the pure governance rules run here.

use crate::Mock;
use evolite_api::*;
use evolite_gov as gov;
use std::time::{Duration, Instant};

mod creation;
mod voting;

const TIP: u32 = 1_200_001;
const NOW: Timestamp = 1_797_595_200;
const NETWORK: dashcore::Network = dashcore::Network::Testnet;

#[derive(Default)]
pub(super) struct Session {
    next_id: u64,
    vote: Option<(BudgetVotePlan, String)>,
    next_step: Option<Instant>,
}

impl Session {
    fn issue(&mut self) -> String {
        self.next_id += 1;
        format!("demo-{}", self.next_id)
    }

    fn schedule(&mut self) {
        self.next_step = Some(Instant::now() + Duration::from_secs(2));
    }
}

fn display_hash(mut bytes: [u8; 32]) -> String {
    bytes.reverse();
    // Display order is reversed relative to the wire. Encode the bytes without hashing again.
    let mut value = String::with_capacity(64);
    for byte in bytes {
        use std::fmt::Write;
        write!(&mut value, "{byte:02x}").expect("writing to a string");
    }
    value
}

fn example_address(marker: u8) -> String {
    evolite_common::voting_key::address([marker; 20], Network::Testnet)
}

pub(super) fn install(snapshot: &mut Snapshot, preset: &str) {
    snapshot.core_budget = build(snapshot, preset).unwrap_or_else(|_| CoreBudget {
        status: CoreBudgetStatus::Unavailable,
        last_error: Some(BudgetError::Malformed),
        ..Default::default()
    });
}

fn build(snapshot: &Snapshot, preset: &str) -> Result<CoreBudget, gov::Error> {
    let params = gov::params(NETWORK)?;
    let blocks = gov::nearest_superblocks(&params, TIP)?;
    let cutoff = gov::voting_cutoff(&params, blocks.next)?;
    let mut view = CoreBudget {
        status: CoreBudgetStatus::Ready,
        params: Some(CoreBudgetParams {
            cycle: params.superblock_cycle,
            maturity_window: params.maturity_window,
            min_quorum: params.min_quorum,
            proposal_fee: params.proposal_fee as Duffs,
            fee_confirmations: params.fee_confirmations,
            update_min: params.update_min,
        }),
        clock: Some(CoreBudgetClock {
            last_superblock: blocks.last,
            next_superblock: blocks.next,
            voting_cutoff: cutoff,
            voting_open: TIP < cutoff,
            eta: gov::estimate_block_time(blocks.next, TIP, NOW)?,
        }),
        peers: BudgetPeers {
            announce_ready: Some(3),
            echo_ready: Some(2),
            connected: 5,
            object_peers: 3,
            vote_peers: 3,
            confirmed_peers: 2,
        },
        verified_peers: 5,
        last_synced_at: Some(NOW),
        ..Default::default()
    };
    if preset == "budget-syncing" {
        view.status = CoreBudgetStatus::Syncing;
        view.clock = None;
        view.peers = BudgetPeers::default();
        view.verified_peers = 0;
        view.last_synced_at = None;
        return Ok(view);
    }
    voting::populate(&mut view, snapshot, preset)?;
    creation::populate(&mut view, &params, preset)?;
    if preset == "budget-error" {
        view.status = CoreBudgetStatus::Unavailable;
        view.offline = true;
        view.last_error = Some(BudgetError::NoPeers);
        view.peers = BudgetPeers::default();
        view.verified_peers = 0;
        view.proposal_creation.enabled = false;
        view.proposal_creation.disabled_reason = Some(BudgetProposalBlock::ReadUnavailable);
        for proposal in &mut view.proposals {
            proposal.voting_open = false;
            proposal.vote_disabled_reason = Some(BudgetError::Offline);
        }
    }
    Ok(view)
}

impl Mock {
    pub(super) fn clear_budget(&mut self) {
        self.budget.vote = None;
        self.budget.next_step = None;
        self.snapshot.core_budget = CoreBudget::default();
    }

    pub(super) fn read_budget(&mut self, refresh: bool) {
        if self.snapshot.core_budget.status == CoreBudgetStatus::Disabled {
            install(&mut self.snapshot, "budget");
        } else if refresh {
            self.refresh_budget(None);
        }
    }

    pub(super) fn refresh_budget(&mut self, proposal: Option<&str>) {
        if self.snapshot.core_budget.status == CoreBudgetStatus::Syncing {
            install(&mut self.snapshot, "budget");
            return;
        }
        let view = &mut self.snapshot.core_budget;
        if view.offline {
            view.status = CoreBudgetStatus::Ready;
            view.last_error = None;
            view.offline = false;
            view.verified_peers = 5;
            view.peers = BudgetPeers {
                announce_ready: Some(3),
                echo_ready: Some(2),
                connected: 5,
                object_peers: 3,
                vote_peers: 3,
                confirmed_peers: 2,
            };
            view.proposal_creation.enabled = true;
            view.proposal_creation.disabled_reason = None;
            for row in &mut view.proposals {
                row.voting_open = row.verified;
                row.vote_disabled_reason =
                    (!row.verified).then_some(BudgetError::UnprovenCollateral);
            }
        }
        voting::confirm(view, proposal);
        creation::advance(view, proposal);
    }

    pub(super) fn tick_budget(&mut self) -> bool {
        let view = &self.snapshot.core_budget;
        let progressing = view.proposal_creation.my_proposals.iter().any(|proposal| {
            matches!(
                proposal.state,
                BudgetProposalState::FeeConfirming {
                    confirmations: Some(_)
                } | BudgetProposalState::ReadyToSubmit
                    | BudgetProposalState::Announced { .. }
            )
        });
        if self.budget.next_step.is_none() && progressing {
            self.budget.schedule();
        }
        if self
            .budget
            .next_step
            .is_none_or(|step| Instant::now() < step)
        {
            return false;
        }
        self.budget.next_step = None;
        self.refresh_budget(None);
        true
    }
}

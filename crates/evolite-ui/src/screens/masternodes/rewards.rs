use crate::components::spend_flow::SpendFlow;
use crate::screen_state::{ScreenState, Why};
use evolite_api::{
    Command, CoreError, Masternode, MasternodeKind, MasternodeRewards, WithdrawalState,
};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

mod pilot;

pub(super) const READ_INTERVAL: Duration = Duration::from_secs(120);
static NEXT_READ: AtomicU64 = AtomicU64::new(1);

struct Reading {
    cancel: Option<evolite_api::read_cancellation::Sender<()>>,
    ask: Option<u64>,
    started: Instant,
    result: Option<Result<MasternodeRewards, CoreError>>,
}

#[derive(Default)]
pub struct Rewards {
    pilot: pilot::Pilot,
    readings: BTreeMap<String, Reading>,
    pub flow: SpendFlow<String>,
    pub outcome: Option<WithdrawalState>,
    #[cfg(feature = "dev-tools")]
    preset: Option<&'static str>,
}

impl Rewards {
    pub(super) fn read(&mut self, node: &Masternode, now: Instant) -> Option<Command> {
        self.read_node(node, now, false)
    }

    fn read_node(&mut self, node: &Masternode, now: Instant, check_now: bool) -> Option<Command> {
        let pro_tx = node.pro_tx.as_str();
        if node.kind != MasternodeKind::Evonode
            || self.readings.get(pro_tx).is_some_and(|read| {
                read.ask.is_some()
                    || (!check_now && now.saturating_duration_since(read.started) < READ_INTERVAL)
            })
        {
            return None;
        }
        let (cancel, cancelled) = evolite_api::read_cancellation::channel();
        let ask = NEXT_READ.fetch_add(1, Ordering::Relaxed);
        let read = self.readings.entry(pro_tx.to_owned()).or_insert(Reading {
            cancel: None,
            ask: Some(ask),
            started: now,
            result: None,
        });
        read.cancel = Some(cancel);
        read.ask = Some(ask);
        read.started = now;
        Some(Command::ReadMasternodeRewards {
            cancelled,
            retry_failed_scan: read.result.is_none(),
            ask,
            pro_tx: pro_tx.to_owned(),
        })
    }

    /// Drafts belong to this page. Submitted withdrawals are tracked until answered.
    pub(crate) fn leave(&mut self) {
        self.close_pilot();
        self.readings.clear();
    }

    pub fn on_read(
        &mut self,
        ask: u64,
        pro_tx: &str,
        result: &Result<MasternodeRewards, CoreError>,
    ) {
        if let Some(read) = self.readings.get_mut(pro_tx)
            && read.ask == Some(ask)
        {
            read.cancel = None;
            read.ask = None;
            read.result = Some(result.clone());
            if let Ok(q) = result {
                self.pilot.reconcile(pro_tx, q);
            }
        }
    }

    pub fn on_result(
        &mut self,
        ask: Option<u64>,
        document_id: Option<[u8; 32]>,
        result: &Result<WithdrawalState, CoreError>,
    ) {
        let answer = match result {
            Ok(WithdrawalState::Failed) => Err(CoreError::NotAvailable(tr!("Not paid out").into())),
            Ok(_) => Ok(()),
            Err(error) => Err(error.clone()),
        };
        let pro_tx = self.flow.signed().cloned();
        if self.flow.on_done(ask, &answer) {
            self.pilot.answered(pro_tx.as_deref(), document_id, result);
            self.outcome = result.as_ref().ok().copied();
            if let Some(pro_tx) = pro_tx
                && !matches!(
                    result,
                    Err(CoreError::WrongPassword | CoreError::LargeSpendNotConfirmed)
                )
            {
                self.readings.remove(&pro_tx);
            }
        }
    }
}

impl ScreenState for Rewards {
    fn forget(&mut self, _: Why) {
        *self = Self::default();
    }

    #[cfg(all(test, demo_core, feature = "dev-tools"))]
    fn flows(&mut self) -> Vec<&mut dyn crate::components::spend_flow::AnyFlow> {
        vec![&mut self.flow]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reward_readings_throttle_per_node_and_discard_another_wallets_reply() {
        let mut state = Rewards::default();
        let now = Instant::now();
        let mut node = Masternode {
            pro_tx: "node".into(),
            kind: MasternodeKind::Evonode,
            service: None,
            status: evolite_api::MasternodeStatus::Active,
            payout: Some("registered".into()),
            collateral: None,
            last_reward: evolite_api::LastReward::Unknown,
            voting_only: false,
            voting_key: None,
            can_vote: evolite_api::VotingKeySource::No,
            share: None,
        };
        let Some(Command::ReadMasternodeRewards {
            ask,
            retry_failed_scan: true,
            ..
        }) = state.read(&node, now)
        else {
            panic!("initial read");
        };
        assert!(state.read(&node, now + Duration::from_secs(119)).is_none());
        assert!(
            state
                .read(
                    &Masternode {
                        pro_tx: "another".into(),
                        ..node.clone()
                    },
                    now
                )
                .is_some()
        );
        let delayed = now + Duration::from_secs(125);
        assert!(state.read(&node, delayed).is_none());
        state.on_read(ask, "node", &Err(CoreError::NotSynced));
        assert_eq!(
            state.readings["node"].result,
            Some(Err(CoreError::NotSynced))
        );
        node.payout = None;
        node.voting_only = true;
        let Some(Command::ReadMasternodeRewards {
            ask: waiting,
            retry_failed_scan: false,
            mut cancelled,
            ..
        }) = state.read(&node, delayed)
        else {
            panic!("refresh")
        };
        assert_eq!(cancelled.try_recv(), Ok(None));
        state.leave();
        assert!(cancelled.try_recv().is_err());
        let Some(Command::ReadMasternodeRewards {
            retry_failed_scan: true,
            ..
        }) = state.read(&node, delayed)
        else {
            panic!("reopen")
        };
        state.on_read(waiting, "node", &Err(CoreError::NotSynced));
        assert!(state.readings["node"].result.is_none());
        state.forget(Why::WalletSwitch);
        state.read(&node, now).unwrap();
        state.on_read(ask, "node", &Err(CoreError::NotSynced));
        assert!(state.readings["node"].result.is_none());
    }
}

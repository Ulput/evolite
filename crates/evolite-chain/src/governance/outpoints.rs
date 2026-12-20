//! A vote's collateral is an identifier, not a proof of ownership by itself.
//! Keep all list entries so that a missing claim cannot lower the quorum.

use crate::chain::Chain;
use dash_spv::{ProgressPercentage, SyncProgress, SyncState};
use dashcore::OutPoint;
use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Tip {
    pub height: u32,
    pub hash: [u8; 32],
    pub time: i64,
}

#[cfg(test)]
thread_local! {
    static SCRIPTED_TIPS: std::cell::RefCell<Option<std::collections::VecDeque<Option<Tip>>>> =
        const { std::cell::RefCell::new(None) };
}

/// Clears the scripted tip when the test ends, even on a panic.
#[cfg(test)]
pub(super) struct ScriptedTips;

#[cfg(test)]
impl Drop for ScriptedTips {
    fn drop(&mut self) {
        SCRIPTED_TIPS.with(|script| *script.borrow_mut() = None);
    }
}

/// Makes [`tip`] answer from the given list, so a test can move the live anchor
/// between two reads of the same attempt.
#[cfg(test)]
pub(super) fn script_tips(tips: impl IntoIterator<Item = Option<Tip>>) -> ScriptedTips {
    SCRIPTED_TIPS.with(|script| *script.borrow_mut() = Some(tips.into_iter().collect()));
    ScriptedTips
}

#[derive(Clone)]
pub(super) struct Member {
    pub pro_tx_hash: [u8; 32],
    pub voting_key_id: [u8; 20],
    pub operator_key: [u8; 48],
    pub active: bool,
    pub is_evonode: bool,
    pub outpoint: Option<OutPoint>,
    pub endpoint: Option<SocketAddr>,
}

#[derive(Clone)]
pub(super) struct Index {
    pub tip: Tip,
    pub members: Vec<Member>,
    by_collateral: HashMap<OutPoint, usize>,
    by_registration: HashMap<[u8; 32], usize>,
    unresolved_keys: HashSet<[u8; 20]>,
}

impl Index {
    pub(super) fn new(tip: Tip, members: Vec<Member>) -> Option<Self> {
        let mut by_collateral = HashMap::new();
        let mut by_registration = HashMap::new();
        let mut unresolved_keys = HashSet::new();
        for (position, member) in members.iter().enumerate() {
            if by_registration
                .insert(member.pro_tx_hash, position)
                .is_some()
            {
                return None;
            }
            if let Some(point) = member.outpoint {
                if point.is_null() || by_collateral.insert(point, position).is_some() {
                    return None;
                }
            } else {
                unresolved_keys.insert(member.voting_key_id);
            }
        }
        Some(Self {
            tip,
            members,
            by_collateral,
            by_registration,
            unresolved_keys,
        })
    }

    pub(super) fn by_pro_tx(&self, hash: &[u8; 32]) -> Option<&Member> {
        self.members.get(*self.by_registration.get(hash)?)
    }

    pub(super) fn member(&self, outpoint: &OutPoint) -> Option<&Member> {
        self.members.get(*self.by_collateral.get(outpoint)?)
    }

    pub(super) fn unresolved(&self, voting_key: &[u8; 20]) -> bool {
        self.unresolved_keys.contains(voting_key)
    }
}

fn recent(timestamp: i64, now: i64) -> bool {
    now.checked_sub(timestamp)
        .is_some_and(|age| (0..=15 * 60).contains(&age))
}

fn synchronized_height(progress: &SyncProgress) -> Option<u32> {
    let headers = progress.headers().ok()?;
    let locks = progress.chainlocks().ok()?;
    let list = progress.masternodes().ok()?;
    let height = headers.tip_height();
    if height == 0
        || list.state() != SyncState::Synced
        || list.current_height() != height
        || list.block_header_tip_height() != height
        || locks.best_validated_height() != height
        || headers.target_height() != height
        || headers.state() != SyncState::Synced
    {
        return None;
    }
    Some(height)
}

fn live_anchor(progress: &SyncProgress) -> Option<(u32, dashcore::BlockHash)> {
    let lock = progress.chainlocks().ok()?.live_chainlock()?;
    (synchronized_height(progress)? == lock.0).then_some(lock)
}

/// A signing or verification attempt must stop if the live anchor changes.
pub(super) async fn tip(chain: &Chain) -> Option<Tip> {
    #[cfg(test)]
    if let Some(scripted) = SCRIPTED_TIPS.with(|script| {
        let mut script = script.borrow_mut();
        script.as_mut().and_then(|queue| queue.pop_front())
    }) {
        return scripted;
    }
    let manager = chain.manager().await.ok()?;
    let spv = manager.spv();
    let session = spv.run_session();
    if session == 0 || !spv.is_running() {
        return None;
    }
    let (height, hash) = live_anchor(&spv.sync_progress().await?)?;
    let time = i64::from(spv.tip_block_time().await?);
    let after = spv.sync_progress().await?;
    if spv.run_session() != session
        || !spv.is_running()
        || live_anchor(&after)? != (height, hash)
        || !std::sync::Arc::ptr_eq(&manager, &chain.manager().await.ok()?)
    {
        return None;
    }
    let now = i64::try_from(SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs()).ok()?;
    recent(time, now).then_some(Tip {
        height,
        hash: hash.to_byte_array(),
        time,
    })
}

pub(super) async fn load(chain: &Chain) -> Option<Index> {
    // The SDK exposes summaries without the list hash. dash-spv truncates the
    // engine on a fork. Require an unchanged live lock, list height and client
    // run across the read, including a stop/restart at the same height.
    let manager = chain.manager().await.ok()?;
    let session = manager.spv().run_session();
    let anchor = tip(chain).await?;
    let rows = chain.budget_claims().await?;
    if tip(chain).await? != anchor
        || manager.spv().run_session() != session
        || !std::sync::Arc::ptr_eq(&manager, &chain.manager().await.ok()?)
    {
        return None;
    }
    let members = rows
        .into_iter()
        .map(|(row, outpoint)| Member {
            pro_tx_hash: row.pro_tx_hash,
            voting_key_id: row.voting_key_id,
            operator_key: row.operator_public_key,
            active: row.is_valid,
            is_evonode: row.is_evonode,
            endpoint: row.service_address,
            outpoint,
        })
        .collect();
    Index::new(anchor, members)
}

#[cfg(test)]
mod tests {
    use super::*;
    use dashcore::Txid;

    #[test]
    fn a_new_target_or_syncing_list_invalidates_the_second_sample_at_the_same_height() {
        use dash_spv::{BlockHeadersProgress, ChainLockProgress, MasternodesProgress};
        let mut progress = SyncProgress::default();
        let mut headers = BlockHeadersProgress::default();
        headers.update_tip_height(8);
        headers.update_target_height(8);
        headers.set_state(SyncState::Synced);
        progress.update_headers(headers.clone());
        let mut locks = ChainLockProgress::default();
        locks.update_best_validated_height(8);
        progress.update_chainlocks(locks);
        let mut list = MasternodesProgress::default();
        list.update_current_height(8);
        list.update_block_header_tip_height(8);
        list.set_state(SyncState::Synced);
        progress.update_masternodes(list.clone());
        assert_eq!(synchronized_height(&progress), Some(8));
        assert!(live_anchor(&progress).is_none());
        let mut after = progress.clone();
        headers.update_target_height(9);
        after.update_headers(headers);
        assert!(synchronized_height(&after).is_none());
        list.set_state(SyncState::Syncing);
        progress.update_masternodes(list);
        assert!(synchronized_height(&progress).is_none());
    }

    #[test]
    fn tip_age_rejects_stale_and_future_clocks() {
        assert!(recent(100, 1_000));
        assert!(!recent(99, 1_000));
        assert!(!recent(1_001, 1_000));
        assert!(!recent(i64::MIN, i64::MAX));
    }

    #[test]
    fn ambiguous_membership_cannot_authorize_a_vote() {
        let anchor = Tip {
            height: 8,
            hash: [1; 32],
            time: 600,
        };
        let point = OutPoint {
            txid: Txid::from_byte_array([3; 32]),
            vout: 0,
        };
        let mut member = Member {
            pro_tx_hash: [2; 32],
            voting_key_id: [4; 20],
            operator_key: [5; 48],
            active: true,
            is_evonode: true,
            outpoint: Some(point),
            endpoint: None,
        };
        let first = member.clone();
        assert!(Index::new(anchor, vec![first.clone(), member.clone()]).is_none());
        member.pro_tx_hash = [6; 32];
        assert!(Index::new(anchor, vec![first.clone(), member.clone()]).is_none());
        member.outpoint = None;
        let index = Index::new(anchor, vec![first, member]).expect("shared voting key");
        assert!(index.unresolved(&[4; 20]));
        assert!(
            index
                .by_pro_tx(&[6; 32])
                .expect("listed")
                .outpoint
                .is_none()
        );
        assert_eq!(index.member(&point).expect("known").pro_tx_hash, [2; 32]);
    }
}

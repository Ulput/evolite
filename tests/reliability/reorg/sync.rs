use super::{Harness, amounts};
use crate::{convert, sync::SyncStatus};
use dash_spv::{BlockHeadersProgress, ChainLockProgress, FiltersProgress, SyncProgress, SyncState};
use evolite_api::{CoreAsOf, SyncStage};
use evolite_local::core_balance::CoreBalance;

pub(super) fn report(tip: u32, target: u32, filters: Option<u32>) -> SyncProgress {
    let mut headers = BlockHeadersProgress::default();
    headers.update_target_height(target);
    headers.update_tip_height(tip);
    headers.set_state(if tip < target {
        SyncState::Syncing
    } else {
        SyncState::Synced
    });
    let mut progress = SyncProgress::default();
    progress.update_headers(headers);
    if let Some(height) = filters {
        let mut pass = FiltersProgress::default();
        pass.update_committed_height(height);
        pass.update_stored_height(height);
        pass.set_state(if height < target {
            SyncState::Syncing
        } else {
            SyncState::Synced
        });
        progress.update_filters(pass);
    }
    let mut locks = ChainLockProgress::default();
    locks.update_best_validated_height(1);
    progress.update_chainlocks(locks);
    progress
}

#[test]
fn rewind_during_count_and_partial_progress_keep_the_last_checked_balance() {
    let h = Harness::new().unwrap();
    let path = h.root().join("core-balance.json");
    let balance = CoreBalance::new(path.clone());
    let (a, b) = amounts();
    let old = a as i64;
    let new = b as i64;
    let mut status = SyncStatus::default();
    status.begin_run();
    status.apply_progress(&report(1, 2, None));
    status.note_wallet_synced(Some(1));
    assert_eq!(convert::sync_info(&status, true).stage, SyncStage::Headers);
    assert_eq!(
        balance.shown(new, convert::coins_known(&status, true), 10),
        (0, Some(CoreAsOf::NotYet))
    );

    status.apply_progress(&report(2, 2, Some(2)));
    status.note_wallet_synced(Some(2));
    assert_eq!(convert::sync_info(&status, true).stage, SyncStage::Done);
    assert_eq!(
        balance.shown(old, convert::count_checked(true, &status, &status), 20),
        (old, None)
    );
    let before = status.clone();

    // A competing branch has advanced. The wallet goes back to the fork,
    // a stale peer then reports only headers, and filters arrive last.
    status.apply_progress(&report(3, 3, Some(1)));
    status.note_wallet_synced(Some(1));
    assert_eq!(status.wallet_at_tip, None);
    assert_eq!(status.filters_at_tip, None);
    let cached = (old, Some(CoreAsOf::Checked(20)));
    assert_eq!(
        balance.shown(0, convert::count_checked(true, &before, &status), 21),
        cached
    );
    status.apply_progress(&report(2, 3, None));
    assert_eq!(convert::sync_info(&status, true).stage, SyncStage::Headers);
    status.apply_progress(&report(3, 3, Some(2)));
    status.note_wallet_synced(Some(2));
    assert_eq!(convert::sync_info(&status, true).stage, SyncStage::Filters);
    assert!(!convert::coins_known(&status, true));
    let partial = status.clone();
    status.apply_progress(&report(3, 3, Some(3)));
    assert!(
        !convert::coins_known(&status, true),
        "client filters outran wallet"
    );
    status.note_wallet_synced(Some(3));
    assert_eq!(convert::sync_info(&status, true).stage, SyncStage::Done);
    let reopened = CoreBalance::new(path.clone());
    assert_eq!(
        reopened.shown(
            old + new,
            convert::count_checked(true, &partial, &status),
            22
        ),
        cached
    );
    assert_eq!(
        reopened.shown(0, convert::count_checked(false, &status, &status), 23),
        cached
    );
    assert_eq!(
        reopened.shown(new, convert::count_checked(true, &status, &status), 24),
        (new, None)
    );
    status.begin_run();
    assert_eq!(
        CoreBalance::new(path).shown(0, convert::coins_known(&status, true), 25),
        (new, Some(CoreAsOf::Checked(24)))
    );
    h.close().unwrap();
}

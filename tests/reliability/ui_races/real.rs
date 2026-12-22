//! Private real dispatcher, without a worker, network, or key material.

#[path = "contract.rs"]
mod contract;

use super::{Paths, TEST_WALLET, core_at, security};
use evolite_api::{Command, Event};
use std::time::Duration;

#[tokio::test]
async fn locked_dispatch_preserves_numbers_and_has_no_outgoing_payment_on_reopen() {
    let dir = tempfile::tempdir().expect("private fixture directory");
    let paths = Paths::new(dir.path().to_owned(), TEST_WALLET);
    // An unreadable vault is a locked wallet, not first launch. Exercise the
    // real loader on each open without constructing a spendable fixture.
    std::fs::create_dir_all(paths.vault.parent().unwrap()).unwrap();
    std::fs::write(&paths.vault, b"{").unwrap();
    // Otherwise the default password gate refuses before send_many sees the lock.
    security::save(dir.path(), TEST_WALLET, false).unwrap();

    tokio::time::timeout(Duration::from_secs(20), async {
        for _ in 0..2 {
            let mut core = core_at(dir.path(), TEST_WALLET);
            assert!(!core.password_each_send);
            contract::locked(&core.snapshot().await);
            let (ack, changed) = core.handle(Command::Lock).await;
            assert!(changed);
            contract::lock_ack(&ack.expect("lock reply"));
            let before = core.snapshot().await;
            contract::locked(&before);

            for id in [17, 18] {
                let (event, changed) = core.handle(contract::probe(id)).await;
                assert!(changed, "dispatcher must request a fresh snapshot");
                let event = event.expect("synchronous refusal");
                contract::refused(&event, id);
                assert!(matches!(&event, Event::Sent { result: Err(reason), .. }
                    if *reason == crate::real::ops::wallet::locked()));
                let after = core.snapshot().await;
                contract::locked(&after);
                assert!(after.wallets == before.wallets, "wallet selection changed");
                assert!(core.unlocked.is_none() && core.switch_to.is_none());
                assert!(core.journal.entries().is_empty());
                assert!(core.outgoing.lock().unwrap().apply(Vec::new()).is_empty());
            }
        }
    })
    .await
    .expect("bounded offline dispatch and reopen");
    dir.close().expect("remove the closed fixture");
}

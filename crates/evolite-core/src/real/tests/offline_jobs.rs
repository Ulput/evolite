use super::*;

#[tokio::test]
async fn offline_dispatch_missing_node_and_stale_answers_leave_the_wallet_alone() {
    let mut core = opened("jobs-missing", "pw");
    core.masternodes = Some(((Some(1000), 0), vec![]));
    let pro_tx = "ab".repeat(32);
    let (event, changed) = core
        .handle(Command::ReadMasternodeUpdate {
            ask: 23,
            pro_tx: pro_tx.clone(),
        })
        .await;
    assert!(changed);
    assert!(
        matches!(event,Some(Event::MasternodeUpdateRead{ask:23,pro_tx:ref id,result:None}) if id==&pro_tx)
    );
    assert_eq!(core.answer_app(23, false, None), Ok(false));
    for (ask, op, expected) in [
        (
            24,
            Spend::ApproveApp {
                id: 23,
                grant: None,
            },
            DoneWhat::App,
        ),
        (
            25,
            Spend::DisconnectApp {
                id: "missing".into(),
            },
            DoneWhat::Disconnect,
        ),
    ] {
        let (event, changed) = core
            .handle(Command::Spend {
                op,
                ask,
                password: Some(pw("pw")),
                large_confirmed: true,
            })
            .await;
        assert!(changed);
        assert!(
            matches!(event,Some(Event::Done{what,ask:Some(id),result:Err(CoreError::NotAvailable(_))}) if what==expected && id==ask)
        );
        assert!(core.app_requests.lock().unwrap().is_empty());
        assert!(core.apps.all().is_empty());
        assert!(!core.identity_busy.is_busy());
        assert_eq!(core.journal.count(), 0);
        assert_eq!(count(&core.chain.proof_reads), 0);
    }
}

#[tokio::test]
async fn offline_dispatch_own_contract_ticks_do_not_repeat_or_rebind_an_inflight_read() {
    use evolite_api::workshop::OwnSearch;
    let mut core = opened("own-ticks", "pw");
    let a = some_identity();
    let b = Identifier::from([9; 32]).to_string(Encoding::Base58);
    *core.wallet_identities.lock().unwrap() = vec![a.clone(), a.clone()];
    core.own_contracts_tick();
    assert_eq!(count(&core.chain.proof_reads), 0);
    lists_in(&core.chain);
    core.own_contracts_tick();
    core.own_contracts_tick();
    *core.wallet_identities.lock().unwrap() = vec![b.clone()];
    core.own_contracts_tick();
    until("both offline reads", || {
        core.own_search_of(&a) == OwnSearch::Failed && core.own_search_of(&b) == OwnSearch::Failed
    })
    .await;
    assert_eq!(count(&core.chain.proof_reads), 2);
    core.own_contracts_tick();
    tokio::task::yield_now().await;
    assert_eq!(count(&core.chain.proof_reads), 2);
    assert!(!core.paths.own_contracts.exists());
    assert!(!core.chain.store_open());
}

use super::*;

fn create(password: Option<Password>) -> Command {
    Command::Spend {
        op: Spend::CreateBudgetProposal {
            draft: ProposalDraft::default(),
            ticket: proposal_ticket("unreviewed", 245).into(),
        },
        password,
        ask: 91,
        large_confirmed: true,
    }
}

#[tokio::test]
async fn stale_proposals_do_not_count_a_password_or_open_storage() {
    let mut core = opened("proposal-password", "right");
    core.password_each_send = false;
    let cache = core.paths.root.join("governance-testnet.sqlite");
    for password in [None, Some(pw("wrong")), Some(pw("right"))] {
        let reply = core.handle(create(password)).await.0;
        let Some(Event::Done {
            what: DoneWhat::BudgetProposal,
            ask: Some(91),
            result: Err(error),
        }) = reply
        else {
            panic!("missing proposal rejection");
        };
        assert!(matches!(
            error,
            CoreError::BudgetProposal(BudgetProposalError::Changed)
        ));
        assert!(!cache.exists());
    }
    assert_eq!(entry(&mut core, TEST_WALLET).wrong_tries, 0);
}

#[tokio::test]
async fn proposal_authorization_is_counted_even_when_ordinary_payments_skip_it() {
    let mut core = opened("proposal-counted", "right");
    core.password_each_send = false;
    let Command::Spend { op, .. } = create(None) else {
        unreachable!()
    };
    let always = op.asks_password_always();
    assert!(always);
    assert!(matches!(
        core.spend_gate(None, always).await,
        Err(CoreError::NotAvailable(_))
    ));
    assert!(matches!(
        core.spend_gate(Some(&pw("wrong")), always).await,
        Err(CoreError::WrongPassword)
    ));
    assert_eq!(entry(&mut core, TEST_WALLET).wrong_tries, 1);
    core.spend_gate(Some(&pw("right")), always).await.unwrap();
    assert_eq!(entry(&mut core, TEST_WALLET).wrong_tries, 0);
}

#[tokio::test]
async fn an_unknown_vote_plan_never_checks_a_password() {
    let mut core = opened("unknown-budget-plan", "right");
    let reply = core
        .handle(Command::BudgetVote {
            plan: "unknown".into(),
            password: pw("wrong"),
            ask: 81,
        })
        .await
        .0;
    assert!(matches!(
        reply,
        Some(Event::BudgetVoteResult {
            ask: 81,
            result: Err(CoreError::Budget(BudgetError::Changed))
        })
    ));
    assert_eq!(entry(&mut core, TEST_WALLET).wrong_tries, 0);
}

#[tokio::test]
async fn locked_budget_commands_do_not_open_a_store_or_retain_a_request() {
    let mut core = core_with_vault("locked-budget", "right");
    let cache = core.paths.root.join("governance-testnet.sqlite");
    let requests = [
        Command::BudgetRead {
            ask: 1,
            refresh: true,
        },
        Command::BudgetRefresh {
            ask: 2,
            proposal: None,
            retry_failed_proofs: true,
        },
        Command::BudgetProposalPreview {
            ask: 3,
            draft: ProposalDraft::default(),
        },
        Command::BudgetProposalRetry {
            ask: 4,
            hash: "absent".into(),
        },
        Command::BudgetProposalCheckRpc { ask: 5 },
        Command::BudgetVotePreview {
            ask: 6,
            proposal: "absent".into(),
            outcome: BudgetOutcome::Yes,
            nodes: vec![],
        },
    ];
    for request in requests {
        let (reply, _) = core.handle(request).await;
        assert!(matches!(
            reply,
            None | Some(Event::BudgetProposalPreviewed {
                ask: 3,
                result: Err(_)
            }) | Some(Event::BudgetProposalRetried {
                ask: 4,
                result: Err(_),
                ..
            }) | Some(Event::BudgetProposalRpcChecked {
                ask: 5,
                result: Err(_)
            }) | Some(Event::BudgetVotePreviewed {
                ask: 6,
                result: Err(_)
            })
        ));
        assert_eq!(core.budget.view(), CoreBudget::default());
        assert!(!cache.exists());
    }
}

#[tokio::test]
async fn disabled_budget_network_refuses_commands_before_password_or_disk_access() {
    const CHILD: &str = "EVOLITE_TEST_BUDGET_NETWORK_GATE";
    if std::env::var_os(CHILD).is_none() {
        let name = concat!(
            module_path!(),
            "::disabled_budget_network_refuses_commands_before_password_or_disk_access"
        );
        let run = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", name.split_once("::").unwrap().1])
            .env(CHILD, "1")
            .output()
            .unwrap();
        assert!(run.status.success() && String::from_utf8_lossy(&run.stdout).contains("1 passed"));
        return;
    }
    assert!(evolite_common::network::choose(Network::Mainnet));
    let mut core = opened("closed-budget-network", "right");
    let (reply, _) = core.handle(create(Some(pw("wrong")))).await;
    assert!(matches!(
        reply,
        Some(Event::Done {
            what: DoneWhat::BudgetProposal,
            ask: Some(91),
            result: Err(CoreError::BudgetProposal(
                BudgetProposalError::DisabledOnMainnet
            )),
        })
    ));
    let (vote, _) = core
        .handle(Command::BudgetVote {
            ask: 22,
            plan: "absent".into(),
            password: pw("wrong"),
        })
        .await;
    assert!(matches!(
        vote,
        Some(Event::BudgetVoteResult {
            ask: 22,
            result: Err(CoreError::Budget(BudgetError::Disabled)),
        })
    ));
    core.handle(Command::BudgetRead {
        ask: 23,
        refresh: true,
    })
    .await;
    assert_eq!(core.budget.view().status, CoreBudgetStatus::Disabled);
    assert!(!core.paths.root.join("governance-mainnet.sqlite").exists());
    assert_eq!(entry(&mut core, TEST_WALLET).wrong_tries, 0);
}

use super::*;
use crate::real::tests::{core_with_vault, every_spend};
use evolite_api::registration::{RegistrationCollateralMethod, RegistrationTerms};
use evolite_api::series::{NewModel, SeriesKind, SeriesTarget};

fn routes() -> Vec<Spend> {
    let mut ops = every_spend();
    ops.push(Spend::CreateBudgetProposal {
        draft: ProposalDraft::default(),
        ticket: proposal_ticket("unreviewed", 245).into(),
    });
    ops
}

fn unchanged(core: &Real) {
    assert!(!core.identity_busy.is_busy());
    assert!(core.spend_ask.is_none());
    assert!(core.unlocked.is_none());
    assert!(!core.chain.store_open() && !core.chain.running());
    assert_eq!(core.chain.proof_reads.load(Ordering::Relaxed), 0);
    assert_eq!(core.chain.starts.load(Ordering::Relaxed), 0);
    assert_eq!(core.journal.count(), 0);
    assert!(core.app_requests.lock().unwrap().is_empty());
    assert!(core.registration.pending_view().is_empty());
    assert!(!core.paths.resync.exists());
}

#[tokio::test]
async fn offline_dispatch_every_spend_refuses_after_the_gate_and_preserves_correlation() {
    let mut core = core_with_vault("dispatch-after-gate", "pw");
    let vault = std::fs::read(&core.paths.vault).unwrap();
    for (n, op) in routes().into_iter().enumerate() {
        let ask = 500 + n as u64;
        let expected = op.what();
        // Exercise the terminal arm even for operations rejected before password checking.
        let (direct, changed) = core.spend(op.clone(), None).await;
        assert!(changed, "{expected:?}");
        let error = match direct {
            Some(Event::Done {
                what,
                result: Err(error),
                ask: None,
            }) if what == expected => error,
            Some(Event::Sent {
                id,
                result: Err(error),
            }) if matches!(&op,Spend::Send{id:i,..}|Spend::SendMany{id:i,..}|Spend::SendMixed{id:i,..} if id==*i) => {
                error
            }
            Some(Event::RewardWithdrawalResult {
                document_id: None,
                result: Err(error),
                ask: None,
            }) if expected == DoneWhat::WithdrawRewards => error,
            event => panic!("{expected:?}: {event:?}"),
        };
        unchanged(&core);
        // Proposal votes check the password inside spend. Refuse before scheduling a vote.
        let password = if matches!(op, Spend::ProposalVote { .. }) {
            assert_eq!(
                error,
                CoreError::NotAvailable(crate::PASSWORD_NEEDED.into())
            );
            None
        } else {
            Some(Password::new("pw".into()))
        };
        let (event, changed) = core
            .handle(Command::Spend {
                op: op.clone(),
                ask,
                password,
                large_confirmed: true,
            })
            .await;
        assert_eq!(
            changed,
            op.enabled_on(crate::network::current()),
            "{expected:?}"
        );
        let reason = match (event, &op) {
            (
                Some(Event::Sent {
                    id,
                    result: Err(error),
                }),
                Spend::Send {
                    id: expected_id, ..
                }
                | Spend::SendMany {
                    id: expected_id, ..
                }
                | Spend::SendMixed {
                    id: expected_id, ..
                },
            ) => {
                assert_eq!(id, *expected_id);
                error
            }
            (
                Some(Event::RewardWithdrawalResult {
                    document_id: None,
                    ask: Some(request),
                    result: Err(error),
                }),
                Spend::WithdrawRewards { .. },
            ) => {
                assert_eq!(request, ask);
                error
            }
            (
                Some(Event::Done {
                    what,
                    result: Err(error),
                    ask: Some(request),
                }),
                _,
            ) if !matches!(expected, DoneWhat::Send | DoneWhat::WithdrawRewards) => {
                assert_eq!((what, request), (expected, ask));
                error
            }
            (other, _) => panic!("{expected:?}: {other:?}"),
        };
        if op.enabled_on(crate::network::current())
            && !matches!(op, Spend::CreateBudgetProposal { .. })
        {
            assert_eq!(reason, error, "{expected:?}");
        }
        unchanged(&core);
        assert!(std::fs::read(&core.paths.vault).unwrap() == vault);
    }
}

#[tokio::test]
async fn offline_dispatch_locked_commands_keep_the_request_and_never_schedule_work() {
    let mut core = core_with_vault("dispatch-commands", "pw");
    let (out, events) = std::sync::mpsc::channel();
    core.out = out;
    let vault = std::fs::read(&core.paths.vault).unwrap();
    // Keep a single handle await site in the debug test's stack frame.
    for (command, check) in locked_commands() {
        let (event, changed) = core.handle(command).await;
        check(&core, event, changed);
        unchanged(&core);
        assert!(core.address_book.entries().is_empty());
        assert!(!core.paths.chain.core_node.exists());
        assert!(events.try_recv().is_err());
        assert!(std::fs::read(&core.paths.vault).unwrap() == vault);
    }
}

type LockedCheck = fn(&Real, Option<Event>, bool);

fn locked_commands() -> Vec<(Command, LockedCheck)> {
    let mut cases: Vec<(Command, LockedCheck)> = Vec::new();
    let password = || Password::new("pw".into());
    let ask = 47;
    let kind = MasternodeKind::Regular;
    macro_rules! refused {
        ($command:expr,$event:pat) => {
            cases.push(($command, |_, event, changed| {
                assert!(changed && matches!(&event, Some($event)), "{event:?}");
            }));
        };
    }
    refused!(
        Command::ReadAppBudgets {
            id: "missing".into()
        },
        Event::Done {
            what: DoneWhat::AppBudgets,
            result: Err(CoreError::NotAvailable(_)),
            ask: None
        }
    );
    refused!(
        Command::ReadIdentityKeys {
            identity: "owner".into()
        },
        Event::Done {
            what: DoneWhat::KeysRead,
            result: Err(CoreError::NotAvailable(_)),
            ask: None
        }
    );
    refused!(
        Command::HideRequest {
            identity_id: "invalid!".into()
        },
        Event::Done {
            what: DoneWhat::Contact,
            result: Err(CoreError::NameNotFound),
            ask: None
        }
    );
    cases.push((
        Command::GiveUpChoices {
            ask,
            label: "sam".into(),
        },
        |_, event, changed| {
            assert!(changed);
            assert!(matches!(
                event,
                Some(Event::GiveUpChoices {
                    ask: 47,
                    label,
                    result: Err(CoreError::NotAvailable(_)),
                }) if label == "sam"
            ));
        },
    ));
    refused!(
        Command::HideNameRequest {
            identity: "owner".into(),
            label: "unknown".into()
        },
        Event::Done {
            what: DoneWhat::Name,
            result: Err(CoreError::NameNotFound),
            ask: None
        }
    );
    refused!(
        Command::SaveAddress {
            address: "invalid!".into(),
            label: "bad".into()
        },
        Event::Done {
            what: DoneWhat::AddressBook,
            result: Err(_),
            ask: None
        }
    );
    refused!(
        Command::PreviewPayment {
            to: "invalid!".into()
        },
        Event::PaymentPreview { result: Err(_), .. }
    );
    refused!(
        Command::CoreNode {
            address: Some(String::new())
        },
        Event::Done {
            what: DoneWhat::CoreNode,
            result: Err(_),
            ask: None
        }
    );
    refused!(
        Command::DrawArt {
            art: "missing".into(),
            side: 32,
            urgent: false
        },
        Event::Art {
            side: 32,
            partial: false,
            result: Err(CoreError::NotAvailable(_)),
            ..
        }
    );
    refused!(
        Command::FitPicture {
            image: vec![],
            room: 20
        },
        Event::PictureFitted {
            result: Err(CoreError::NotAvailable(_))
        }
    );
    refused!(
        Command::CheckContract {
            identity: "owner".into(),
            draft: evolite_api::contracts::ContractDraft::NftCollection {
                description: None,
                keywords: vec![],
                main_contract: None
            }
        },
        Event::ContractChecked {
            result: Err(CoreError::NotAvailable(_)),
            ..
        }
    );
    refused!(
        Command::PlanSeries {
            target: SeriesTarget {
                identity: "owner".into(),
                contract: "c".into(),
                model: "m".into()
            },
            kind: SeriesKind::Mint { count: 3 }
        },
        Event::SeriesPlanned {
            kind: SeriesKind::Mint { count: 3 },
            result: Err(CoreError::NotAvailable(_)),
            ..
        }
    );
    refused!(
        Command::PlanModel {
            identity: "owner".into(),
            contract: "c".into(),
            model: NewModel {
                name: "model".into(),
                description: String::new(),
                supply: 1,
                image: vec![]
            },
            mint: 1
        },
        Event::ModelPlanned {
            result: Err(CoreError::NotAvailable(_))
        }
    );
    refused!(
        Command::BudgetProposalDiscardDraft {
            draft_id: "missing".into()
        },
        Event::Done {
            what: DoneWhat::BudgetProposalDraft,
            result: Err(_),
            ask: None
        }
    );
    refused!(
        Command::BudgetProposalSetSubmitConfig {
            ask,
            config: ProposalSubmitConfig {
                transport: ProposalSubmitTransport::P2p,
                rpc_host: None,
                auth: None,
                remote_consent: None
            }
        },
        Event::BudgetProposalConfigSaved {
            ask: 47,
            result: Err(_)
        }
    );
    cases.push((Command::BudgetStop { ask }, |core, event, changed| {
        assert!(matches!((event, changed), (None, true)));
        assert_eq!(core.budget.view(), CoreBudget::default());
        assert!(!core.paths.root.join("governance-testnet.sqlite").exists());
    }));
    refused!(
        Command::ListRegistrationCollateral { ask, kind },
        Event::RegistrationCollateral {
            ask: 47,
            result: Err(_)
        }
    );
    refused!(
        Command::PrepareRegistration { ask, kind },
        Event::RegistrationDraft {
            ask: 47,
            result: Err(_)
        }
    );
    refused!(
        Command::PreviewRegistration {
            ask,
            terms: RegistrationTerms {
                kind,
                method: RegistrationCollateralMethod::Internal,
                collateral: None,
                service: String::new(),
                payout_address: None,
                operator: None,
                operator_reward: 0
            }
        },
        Event::RegistrationPreview {
            ask: 47,
            result: Err(_)
        }
    );
    refused!(
        Command::TransferRegistrationCollateral {
            ask,
            password: password()
        },
        Event::RegistrationTransfer {
            ask: 47,
            result: Err(_)
        }
    );
    refused!(
        Command::CheckRegistrationTransfer {
            ask,
            txid: "missing".into()
        },
        Event::RegistrationTransferChecked {
            ask: 47,
            result: Err(_),
            ..
        }
    );
    refused!(
        Command::SubmitRegistration {
            ask,
            ticket: [7; 16],
            password: password()
        },
        Event::RegistrationSubmitted {
            ask: 47,
            result: Err(_)
        }
    );
    refused!(
        Command::ResendRegistration {
            ask,
            id: "missing".into(),
            password: password()
        },
        Event::RegistrationSubmitted {
            ask: 47,
            result: Err(_)
        }
    );
    refused!(
        Command::CheckRegistrationStatus {
            ask,
            id: "missing".into()
        },
        Event::RegistrationStatus {
            ask: 47,
            result: Err(_),
            ..
        }
    );
    refused!(
        Command::RevealRegistrationSecret {
            ask,
            password: password()
        },
        Event::RegistrationSecret {
            ask: 47,
            result: Err(_)
        }
    );
    refused!(
        Command::ListCoins { ask },
        Event::Coins {
            ask: 47,
            result: Err(_)
        }
    );
    refused!(
        Command::PreviewMixed {
            ask,
            to: "nowhere".into(),
            amount: 1
        },
        Event::MixedPreview {
            ask: 47,
            result: Err(_)
        }
    );
    refused!(
        Command::PreviewMixedLock {
            ask,
            to: MixedTo::Identity,
            amount: 1
        },
        Event::MixedLockPreview {
            ask: 47,
            result: Err(_)
        }
    );
    refused!(
        Command::OpenAppLink {
            text: "invalid".into(),
            ask: Some(ask)
        },
        Event::AppRequest {
            ask: Some(47),
            request: Err(_)
        }
    );
    refused!(
        Command::ForgetApp { id: "gone".into() },
        Event::Done {
            what: DoneWhat::ForgetApp,
            result: Err(_),
            ask: None
        }
    );
    refused!(
        Command::Resync,
        Event::Done {
            what: DoneWhat::Resync,
            result: Err(_),
            ask: None
        }
    );
    cases.push((
        Command::CancelRegistrationPreview { ticket: [7; 16] },
        |_, event, changed| assert!(matches!((event, changed), (None, false))),
    ));
    cases
}

#[tokio::test]
async fn offline_dispatch_local_commands_change_only_the_requested_state() {
    use evolite_api::workshop::WorkshopAsk;
    let mut core = core_with_vault("dispatch-local", "pw");
    let (out, events) = std::sync::mpsc::channel();
    core.out = out;
    let vault = std::fs::read(&core.paths.vault).unwrap();
    let run = core.discovery_run.load(Ordering::Relaxed);
    for command in [
        Command::AutoLock {
            after_secs: Some(33),
        },
        Command::Touch,
        Command::StrangerPictures { on: true },
        Command::RefreshContacts,
        Command::ReadAllCredits,
        Command::ReadTokenHistory {
            token: Some("missing".into()),
            earlier: false,
        },
        Command::ReadTokenPage {
            token_id: "missing".into(),
            check: None,
        },
    ] {
        assert!(matches!(core.handle(command).await, (None, false)));
        unchanged(&core);
    }
    assert_eq!(core.auto_lock, Some(Duration::from_secs(33)));
    assert!(
        core.name_search
            .lock()
            .unwrap()
            .pictures
            .load(Ordering::Relaxed)
    );
    assert_eq!(core.credits_all_asked.round(false), (true, true));
    assert!(matches!(
        core.handle(Command::SuggestNames { prefix: String::new(), seq: 61 }).await,
        (Some(Event::NameSuggestions { seq: 61, result: Ok(rows) }), false) if rows.is_empty()
    ));
    assert!(matches!(
        core.handle(Command::ReadWorkshop {
            ask: WorkshopAsk::Collections
        })
        .await,
        (
            Some(Event::Workshop {
                ask: WorkshopAsk::Collections,
                result: Err(CoreError::Failed(_))
            }),
            false
        )
    ));
    core.name_requests
        .put(name_requests::NameRequest::new(
            "owner",
            "sam",
            &Default::default(),
            0,
            now(),
            10,
            20,
        ))
        .unwrap();
    core.receive_address = Some(("old".into(), 1));
    let facts = core.tokens.facts_handle();
    let cached = std::time::Instant::now() + Duration::from_secs(86_400);
    *facts.lock().unwrap() = Some(("owner".into(), cached, chain::TokenFacts::default()));
    for command in [
        Command::CheckUpdate { on: false },
        Command::FiatRate { currency: None },
        Command::ReceiveAddress { fresh: true },
        Command::ChooseIdentity {
            id: "unknown".into(),
        },
        Command::FindIdentities,
        Command::CloseNameNotice {
            identity: "owner".into(),
            label: "sam".into(),
        },
        Command::ReadTokenPrices,
        Command::StopSeries { id: 8 },
        Command::CloseSeries { id: 8 },
    ] {
        assert!(matches!(core.handle(command).await, (None, true)));
        unchanged(&core);
    }
    assert!(core.fresh_receive && core.receive_address.is_none());
    assert!(
        facts
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|(owner, at, _)| owner == "owner" && *at < cached)
    );
    assert!(core.update_task.is_none() && core.fiat_task.is_none());
    assert_eq!(core.discovery_run.load(Ordering::Relaxed), run);
    assert!(core.name_requests.load()[0].notice_closed);
    assert!(matches!(
        core.handle(Command::ForgetAddress {
            address: "missing".into()
        })
        .await,
        (
            Some(Event::Done {
                what: DoneWhat::AddressBook,
                result: Ok(()),
                ask: None
            }),
            true
        )
    ));
    assert!(core.address_book.entries().is_empty());
    for _ in 0..2 {
        assert!(matches!(
            core.handle(Command::TrustIssuer {
                issuer: " owner ".into()
            })
            .await,
            (
                Some(Event::Done {
                    what: DoneWhat::Collection,
                    result: Ok(()),
                    ask: None
                }),
                true
            )
        ));
    }
    assert_eq!(core.trusted_issuers.read(Clone::clone), ["owner"]);
    assert!(matches!(
        core.handle(Command::NewPhrase { words: 12 }).await,
        (Some(Event::NewPhrase(phrase)), true) if phrase.words().len() == 12
    ));
    assert!(core.pending.is_some());
    assert!(events.try_recv().is_err());
    assert!(std::fs::read(&core.paths.vault).unwrap() == vault);
    unchanged(&core);
}

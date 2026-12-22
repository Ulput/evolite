//! Runs an isolated Real with loopback SPV peers and an in-process Platform peer.
use super::*;
use evolite_api::backup::BackupError;

pub(crate) fn run(
    root: PathBuf,
    reply: evolite_api::TrainingReply,
    inbox: Receiver<Command>,
    out: Sender<Event>,
    wake: Arc<dyn Fn() + Send + Sync>,
    ready: std::sync::mpsc::SyncSender<Result<(), String>>,
) {
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_stack_size(8 << 20)
        .enable_time()
        .enable_io()
        .build()
    {
        Ok(runtime) => runtime,
        Err(e) => {
            let _ = ready.send(Err(e.to_string()));
            return;
        }
    };
    let lock = runtime.block_on(async move {
        let path = crate::Core::training_profile_dir(&root, reply);
        let (mut core, lock) = match open(path, reply, out.clone(), wake.clone()).await {
            Ok(core) => core,
            Err(e) => {
                let _ = ready.send(Err(e));
                return None;
            }
        };
        let _ = ready.send(Ok(()));
        loop {
            if core.idle_too_long() {
                let (event, _) = core.handle(Command::Lock).await;
                run::answer(&out, &*wake, event);
                core.dirty.store(true, Ordering::Relaxed);
            }
            if core.dirty.swap(false, Ordering::Relaxed) {
                let snapshot = core.snapshot().await;
                let _ = out.send(snapshot_event(snapshot));
                wake();
            }
            match inbox.try_recv() {
                Ok(command) if offline_command(&command) => {
                    let (event, changed) = core.handle(command).await;
                    run::answer(&out, &*wake, event);
                    if changed {
                        core.dirty.store(true, Ordering::Relaxed);
                    }
                }
                Ok(Command::Spend { op, ask, .. }) => {
                    let why = CoreError::NotAvailable(
                        "The offline demo peer does not support this operation yet".into(),
                    );
                    let event = op.refused(why).answering(ask);
                    run::answer(&out, &*wake, Some(event));
                }
                Ok(Command::SaveBackup { .. }) => {
                    let event = Event::BackupSaved(Err(BackupError::TrainingUnavailable));
                    run::answer(&out, &*wake, Some(event));
                }
                Ok(Command::RestoreBackup { .. }) => {
                    let event = Event::BackupRestored(Err(BackupError::TrainingUnavailable));
                    run::answer(&out, &*wake, Some(event));
                }
                Ok(Command::RevealIdentityKey { .. }) => {
                    let event = Event::IdentityKeyRevealed(Err(CoreError::NotAvailable(
                        tr!("This action is unavailable in the training wallet").into(),
                    )));
                    run::answer(&out, &*wake, Some(event));
                }
                // The dialog waits for this answer; the training wallet has no protocol-15 peer.
                Ok(Command::GiveUpChoices { ask, label }) => {
                    let event = Event::GiveUpChoices {
                    ask,
                        label,
                        result: Err(CoreError::NotAvailable(
                            tr!("This action is unavailable in the training wallet").into(),
                        )),
                    };
                    run::answer(&out, &*wake, Some(event));
                }
                // The deletion dialog waits for `Done`; without this arm the filter would
                // drop the command and the dialog would never leave its waiting state.
                Ok(Command::DeleteWallet { wallet, .. }) => {
                    let other = wallet
                        .as_deref()
                        .is_some_and(|id| id != core.wallet.as_str());
                    let event = Event::Done {
                        what: if other {
                            DoneWhat::DeleteOther
                        } else {
                            DoneWhat::Delete
                        },
                        result: Err(CoreError::NotAvailable(tr!(
                            "The training wallet cannot be deleted here: close the demo and remove its data folder"
                        ).into())),
                        ask: None,
                    };
                    run::answer(&out, &*wake, Some(event));
                }
                Ok(other) => {
                    if let Some(event) = refuse_budget(other) {
                        run::answer(&out, &*wake, Some(event));
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    core.chain.let_store_go().await;
                    return Some(lock);
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    tokio::time::sleep(Duration::from_millis(12)).await
                }
            }
        }
    });
    drop(runtime);
    drop(lock);
}

// The training peer cannot verify Core governance. Keep the disabled snapshot
// and answer pending dialogs without opening a journal or contacting a peer.
fn refuse_budget(command: Command) -> Option<Event> {
    let disabled = CoreError::Budget(BudgetError::Disabled);
    let off = CoreError::BudgetProposal(BudgetProposalError::FeatureOff);
    match command {
        Command::BudgetRead { .. } | Command::BudgetRefresh { .. } | Command::BudgetStop { .. } => {
            None
        }
        Command::BudgetVotePreview { ask, .. } => Some(Event::BudgetVotePreviewed {
            ask,
            result: Err(disabled),
        }),
        Command::BudgetVote { ask, .. } => Some(Event::BudgetVoteResult {
            ask,
            result: Err(disabled),
        }),
        Command::BudgetProposalPreview { ask, .. } => Some(Event::BudgetProposalPreviewed {
            ask,
            result: Err(off),
        }),
        Command::BudgetProposalRetry { ask, hash } => Some(Event::BudgetProposalRetried {
            ask,
            hash,
            result: Err(off),
        }),
        Command::BudgetProposalDiscardDraft { .. } => Some(Event::Done {
            ask: None,
            what: DoneWhat::BudgetProposalDraft,
            result: Err(off),
        }),
        Command::BudgetProposalSetSubmitConfig { ask, .. } => {
            Some(Event::BudgetProposalConfigSaved {
                ask,
                result: Err(off),
            })
        }
        Command::BudgetProposalCheckRpc { ask } => Some(Event::BudgetProposalRpcChecked {
            ask,
            result: Err(off),
        }),
        // Other filtered commands have no separate reply.
        _ => None,
    }
}

// The training wallet handles local commands normally. Platform reads and credit
// transfers use the training peer. Core spends use the wallet's SPV broadcaster.
fn offline_command(command: &Command) -> bool {
    matches!(
        command,
        Command::Touch
            | Command::NewPhrase { .. }
            // The restore screen validates the phrase here and then creates the wallet with
            // the same local `CreateWallet`: a dropped command left that screen waiting.
            | Command::UsePhrase { .. }
            | Command::CreateWallet { .. }
            | Command::Unlock { .. }
            | Command::Lock
            | Command::AutoLock { .. }
            | Command::SetPasswordEachSend { .. }
            | Command::SetLargeSpend { .. }
            | Command::ChangePassword { .. }
            | Command::AdvancedFeatures { .. }
            | Command::SignMessage { .. }
            | Command::ExportXpub { .. }
            | Command::RevealPhrase { .. }
            | Command::AskPhraseCheck { .. }
            | Command::CheckPhraseWords { .. }
            | Command::ReceiveAddress { .. }
            | Command::SaveAddress { .. }
            | Command::ForgetAddress { .. }
            | Command::ListRegistrationCollateral { .. }
            | Command::PrepareRegistration { .. }
            | Command::PreviewRegistration { .. }
            | Command::CancelRegistrationPreview { .. }
            | Command::TransferRegistrationCollateral { .. }
            | Command::CheckRegistrationTransfer { .. }
            | Command::SubmitRegistration { .. }
            | Command::ResendRegistration { .. }
            | Command::CheckRegistrationStatus { .. }
            | Command::RevealRegistrationSecret { .. }
            | Command::ListCoins { .. }
            | Command::PreviewPayment { .. }
            | Command::SetNote { .. }
            | Command::SetTaxTransfer { .. }
            | Command::ResolveName { .. }
            | Command::CheckName { .. }
            | Command::SuggestNames { .. }
            | Command::TryFileAgain { .. }
            | Command::StartFileOver { .. }
            | Command::ChooseIdentity { .. }
            | Command::ReadIdentityKeys { .. }
            | Command::RefreshContacts
            | Command::ReadAllCredits
            // Stage 4.1: the tokens the training network seeds answer these from the same
            // probes the real reads make, so the list, the add dialog and its facts work.
            | Command::FindMyTokens
            | Command::FindToken { .. }
            | Command::SearchTokens { .. }
            | Command::TrackToken { .. }
            // History's «Tokens» is a read with no dialog to wait on: the same snapshot
            // answers it, and the training network has no transfers to show.
            | Command::ReadTokenHistory { .. }
            | Command::Spend {
                op: Spend::AddName { .. }
                    | Spend::SaveProfile { .. }
                    | Spend::AddContact { .. }
                    | Spend::AcceptContact { .. }
                    | Spend::CreateIdentity { .. }
                    | Spend::TopUpIdentity { .. }
                    | Spend::ResumeIdentity
                    | Spend::ResumeTopUp,
                ..
            }
            | Command::Spend {
                op: Spend::Send {
                    from: Source::Credits | Source::Core,
                    ..
                },
                ..
            }
            | Command::Spend {
                op: Spend::SendMany { .. },
                ..
            }
    )
}

async fn open(
    path: PathBuf,
    reply: evolite_api::TrainingReply,
    out: Sender<Event>,
    wake: Arc<dyn Fn() + Send + Sync>,
) -> Result<(Real, std::fs::File), String> {
    let lock = lock_data_dir(&path)
        .map_err(|e| e.to_string())?
        .ok_or("Demo already open")?;
    let chain = Chain::credit_demo(reply, path.join("submissions.log"));
    let mut core = Real::new(path, "c0ed1700".into(), out, wake);
    chain.open_training_store(&core.paths.chain).await?;
    core.chain = Arc::new(chain);
    core.dirty.store(true, Ordering::Relaxed);
    Ok((core, lock))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filtered(command: Command) -> Option<Event> {
        assert!(!offline_command(&command));
        refuse_budget(command)
    }

    #[test]
    fn training_never_opens_a_governance_session_or_accepts_a_ballot() {
        for request in [
            Command::BudgetRead {
                ask: 1,
                refresh: true,
            },
            Command::BudgetRefresh {
                ask: 2,
                proposal: None,
                retry_failed_proofs: true,
            },
            Command::BudgetStop { ask: 3 },
        ] {
            assert!(filtered(request).is_none());
        }
        assert!(matches!(
            filtered(Command::BudgetVotePreview {
                ask: 4,
                proposal: "object".into(),
                outcome: BudgetOutcome::Yes,
                nodes: vec![],
            }),
            Some(Event::BudgetVotePreviewed {
                ask: 4,
                result: Err(CoreError::Budget(BudgetError::Disabled))
            })
        ));
        assert!(matches!(
            filtered(Command::BudgetVote {
                ask: 5,
                plan: "plan".into(),
                password: Password::new(String::new()),
            }),
            Some(Event::BudgetVoteResult {
                ask: 5,
                result: Err(CoreError::Budget(BudgetError::Disabled))
            })
        ));
    }

    #[test]
    fn training_refuses_proposal_dialogs_with_the_original_request_numbers() {
        use BudgetProposalError::FeatureOff;
        assert!(matches!(
            filtered(Command::BudgetProposalPreview {
                ask: 6,
                draft: ProposalDraft::default()
            }),
            Some(Event::BudgetProposalPreviewed {
                ask: 6,
                result: Err(CoreError::BudgetProposal(FeatureOff))
            })
        ));
        assert!(matches!(
            filtered(Command::BudgetProposalRetry { ask: 7, hash: "object".into() }),
            Some(Event::BudgetProposalRetried {
                ask: 7, hash, result: Err(CoreError::BudgetProposal(FeatureOff)),
            }) if hash.as_str() == "object"
        ));
        assert!(matches!(
            filtered(Command::BudgetProposalDiscardDraft {
                draft_id: "draft".into()
            }),
            Some(Event::Done {
                ask: None,
                what: DoneWhat::BudgetProposalDraft,
                result: Err(CoreError::BudgetProposal(FeatureOff))
            })
        ));
        let config = ProposalSubmitConfig {
            transport: ProposalSubmitTransport::Rpc,
            rpc_host: None,
            auth: None,
            remote_consent: None,
        };
        assert!(matches!(
            filtered(Command::BudgetProposalSetSubmitConfig { ask: 8, config }),
            Some(Event::BudgetProposalConfigSaved {
                ask: 8,
                result: Err(CoreError::BudgetProposal(FeatureOff))
            })
        ));
        assert!(matches!(
            filtered(Command::BudgetProposalCheckRpc { ask: 9 }),
            Some(Event::BudgetProposalRpcChecked {
                ask: 9,
                result: Err(CoreError::BudgetProposal(FeatureOff))
            })
        ));
        // The spend dispatcher supplies its own correlated rejection.
        assert!(!offline_command(&Command::Spend {
            ask: 10,
            large_confirmed: true,
            password: None,
            op: Spend::CreateBudgetProposal {
                draft: ProposalDraft::default(),
                ticket: "plan".into()
            },
        }));
    }
}

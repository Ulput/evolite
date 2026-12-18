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
                // Commands with no answer of their own: the settings, the previews and the
                // reads that only refresh a snapshot. A command a screen waits on must be
                // handled above or answered with a refusal, or its dialog waits for ever.
                Ok(_) => {}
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

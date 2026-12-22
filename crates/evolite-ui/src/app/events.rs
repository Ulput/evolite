//! The core's answers, each handed to whoever asked. Every kind of answer has its arm — a new
//! kind does not compile until it is given a place here.

use super::{App, demo_notes_in_language, start_again};
use crate::screens::{self, Screen};
use evolite_api::{CoreError, DoneWhat, Event, Snapshot};

/// What a `Done` carries.
type Answer = Result<(), CoreError>;

impl App {
    /// Hands each answer from the core to whoever asked.
    pub(super) fn take_events(&mut self, ctx: &egui::Context) {
        let events = self.core.events();
        #[cfg(all(test, demo_core, feature = "dev-tools"))]
        let events = super::ui_tests::HeldCoinReply::route(&mut self.held_coin_reply, events);
        for event in events {
            #[cfg(all(test, demo_core, feature = "dev-tools"))]
            if super::ui_tests::observe_dialog_checkpoint(&event) {
                continue;
            }
            #[cfg(test)]
            let event = self.as_paid(event);
            #[cfg(test)]
            self.note_last_done(&event);
            self.hand_over(ctx, &event);
            if let Some(o) = &mut self.onboarding {
                o.on_event(&event);
            }
            #[cfg(all(test, demo_core, feature = "dev-tools"))]
            self.word_replies.delivered(&event);
        }
    }

    /// Under test with `pretend_paid`: a spend the demo core cannot make is taken as made.
    #[cfg(test)]
    fn as_paid(&self, event: Event) -> Event {
        match event {
            Event::Done {
                what,
                result: Err(CoreError::NotAvailable(_)),
                ask,
            } if self.pretend_paid => Event::Done {
                what,
                result: Ok(()),
                ask,
            },
            Event::Sent {
                id,
                result: Err(CoreError::NotAvailable(_)),
            } if self.pretend_paid => Event::Sent {
                id,
                result: Ok(evolite_api::SentPayment {
                    txid: "demo".into(),
                    amount: 0,
                    fee: 0,
                    relayed: true,
                }),
            },
            other => other,
        }
    }

    /// Under test: the last answer to something done, for the tests to read.
    #[cfg(test)]
    fn note_last_done(&mut self, event: &Event) {
        match event {
            Event::Done { what, result, .. } => {
                self.last_done = Some((
                    format!("{what:?} {:?}", result.as_ref().err()),
                    result.is_ok(),
                ));
            }
            Event::Sent { result, .. } => {
                self.last_done =
                    Some((format!("Send {:?}", result.as_ref().err()), result.is_ok()));
            }
            Event::AddressFunded { .. } => {
                self.last_done = Some(("FundAddress".into(), true));
            }
            Event::RewardWithdrawalResult { result, .. } => {
                self.last_done = Some((
                    format!("WithdrawRewards {:?}", result.as_ref().err()),
                    result.is_ok(),
                ));
            }
            _ => {}
        }
    }

    /// The shared-exit answers and the events of the still-pending proposal screens.
    fn shared_event(&mut self, event: &Event) -> bool {
        match event {
            Event::SharedExitReviewed(ask, result) => self.shared_exit.reviewed(*ask, result),
            Event::SharedExitPrepared(ask, result) => self.shared_exit.prepared(*ask, result),
            // The proposal, standby and reward-update screens wait for the approved N1-N4
            // mockups; the core answers are kept out of the exit flow until then.
            Event::SharedProposalOpened(_, _)
            | Event::SharedProposalConsentSigned(_, _)
            | Event::SharedProposalFundingSigned(_, _)
            | Event::SharedStandbyPrepared(_, _)
            | Event::SharedRewardReviewed(_, _)
            | Event::SharedRewardPrepared(_, _)
            | Event::SharedCoinsDeclined(_, _) => {}
            _ => return false,
        }
        true
    }

    fn on_backup_saved(&mut self, result: &Result<String, evolite_api::backup::BackupError>) {
        self.settings.backup_file.waiting = None;
        self.settings.backup_file.said = Some(crate::backup_file::said_saved(result));
    }

    fn on_backup_restored(
        &mut self,
        result: &Result<evolite_api::backup::Restored, evolite_api::backup::BackupError>,
    ) {
        self.settings.backup_file.waiting = None;
        if let Ok(restored) = result
            && let Some(from) = restored.settings.as_deref()
        {
            self.take_backup_settings(from);
        }
        self.settings.backup_file.said = Some(crate::backup_file::said_restored(result));
    }

    #[allow(clippy::too_many_lines, reason = "one pass over core events")]
    fn hand_over(&mut self, ctx: &egui::Context, event: &Event) {
        self.budget.on_event(event);
        if self.shared_event(event) {
            return;
        }
        match event {
            Event::MasternodeUpdateRead {
                ask,
                pro_tx,
                result,
            } => {
                self.masternode_updates
                    .on_read(*ask, pro_tx, result.as_ref());
            }
            Event::Proposals { .. }
            | Event::ProposalVotes { .. }
            | Event::ProposalOutcome { .. } => self.proposals.event(event),
            Event::VoteOutcome { ask, node, outcome } => {
                self.voting.on_vote_outcome(*ask, node, outcome);
            }
            Event::VotingContestsRead {
                ask,
                contests,
                partial,
            } => {
                self.voting.on_contests_read(*ask, contests, *partial);
            }
            Event::NodeVotesRead {
                ask,
                node,
                votes,
                read,
                total,
            } => {
                self.voting
                    .on_node_votes_read(*ask, node.as_deref(), votes, *read, *total);
            }
            Event::VotingKeyChanged(_)
            | Event::ContenderLinkRead { .. }
            | Event::BudgetVotePreviewed { .. }
            | Event::BudgetVoteResult { .. }
            | Event::BudgetProposalPreviewed { .. }
            | Event::BudgetProposalRetried { .. }
            | Event::BudgetProposalConfigSaved { .. }
            | Event::BudgetProposalRpcChecked { .. } => {}
            Event::Snapshot(snapshot) => self.on_snapshot(ctx, snapshot),
            Event::Done { what, result, ask } => self.on_done(ctx, *what, result, *ask),
            Event::Progress { what, fraction } => self.on_progress(what, *fraction),
            Event::NameSuggestions { seq, result } => {
                self.send.names.on_answer(*seq, result);
                self.contacts.on_suggestions(*seq, result);
            }
            Event::NameResolved { name, result } => {
                if *name == self.send.asked {
                    self.send.resolution = Some(result.clone());
                }
                self.contacts.on_resolved(name, result);
                self.tokens.on_resolved(name, result);
            }
            Event::Sent { id, result } => self.send.on_sent(*id, result),
            Event::Settled { id, outcome } => self.send.on_settled(*id, *outcome),
            Event::PaymentPreview { to, result } => self.send.on_preview(to, result),
            Event::MasternodeRewards {
                ask,
                pro_tx,
                result,
            } => self.masternode_rewards.on_read(*ask, pro_tx, result),
            Event::RewardWithdrawalResult {
                ask,
                result,
                document_id,
            } => self
                .masternode_rewards
                .on_result(*ask, *document_id, result),
            Event::RegistrationCollateral { ask, result } => {
                self.masternode_registration.on_collateral(*ask, result);
            }
            Event::RegistrationDraft { ask, result } => {
                self.masternode_registration.on_draft(*ask, result);
            }
            Event::RegistrationPreview { ask, result } => {
                self.masternode_registration.on_preview(*ask, result);
            }
            Event::RegistrationTransfer { ask, result } => {
                self.masternode_registration.on_transfer(*ask, result);
            }
            Event::RegistrationTransferChecked { ask, txid, result } => self
                .masternode_registration
                .on_transfer_checked(*ask, txid, result),
            Event::RegistrationSubmitted { ask, result } => {
                self.masternode_registration.on_submitted(*ask, result);
            }
            Event::RegistrationStatus { ask, id, result } => {
                self.masternode_registration.on_status(*ask, id, result);
            }
            Event::RegistrationSecret { ask, result } => {
                self.masternode_registration.on_secret(*ask, result);
            }
            Event::Coins { ask, result } => {
                // Each takes only the answer to its own ask.
                self.send.on_coins(*ask, result);
                self.receive.on_coins(*ask, result);
            }
            // The plan of a payment from «Mixed».
            Event::MixedPreview { ask, result } => self.send.on_mixed_preview(*ask, result),
            // Step 2: the plan of fully mixed coins to Platform — each screen takes
            // only its own ask's.
            Event::MixedLockPreview { ask, result } => {
                self.create_identity.pool.mixed.on_preview(*ask, result);
                self.pool.mixed.on_preview(*ask, result);
                if let Some(top_up) = self.identity.top_up.as_mut() {
                    top_up.mixed.on_preview(*ask, result);
                }
            }
            Event::PhraseRevealed(result) => self.settings.on_revealed(result.clone()),
            Event::MessageSigned(result) => self.message.on_signed(result),
            Event::Xpub(result) => self.settings.on_xpub(result.clone()),
            Event::BackupSaved(result) => self.on_backup_saved(result),
            Event::BackupRestored(result) => self.on_backup_restored(result),
            Event::IdentityKeyRevealed(result) => self.identity_keys.on_revealed(result.clone()),
            Event::PhraseCheck(result) => self.settings.on_phrase_questions(result),
            Event::PhraseChecked {
                wrong,
                passphrase_wrong,
            } => self.settings.on_phrase_checked(
                *wrong,
                *passphrase_wrong,
                chrono::Utc::now().timestamp(),
            ),
            Event::AppRequest { request, ask } => {
                if let Ok(request) = request
                    && self.settings.is_on("notify-apps")
                    && !ctx.input(|i| i.focused)
                {
                    self.notifier.show(&crate::notify::app_request(
                        &crate::screens::app_requests::app_label(&request.app),
                    ));
                }
                self.requests.on_request(request.clone(), *ask);
            }
            // R-11: a vote's result, even with the window in the background.
            Event::NameContestEnded {
                identity,
                label,
                result,
            } => {
                if let Some(note) = crate::notify::name_contest(label, *result) {
                    self.notifier.show_contest(&note, identity, label);
                }
            }
            Event::GiveUpChoices { ask, label, result } => {
                self.identity.on_give_up_choices(*ask, label, result);
            }
            Event::NameChecked { label, result } => {
                if *label == self.create_identity.asked {
                    self.create_identity.check = Some(result.clone());
                }
                self.identity.on_name_checked(label, result);
            }
            Event::AddressFunded { credited } => self.fund_address.on_funded(*credited),
            // W2: the new collection's check, its registration and its answer.
            Event::ContractChecked { draft, result, .. } => {
                self.workshop.new.on_checked(draft, result)
            }
            Event::ContractRegistered { id, .. } => self.workshop.new.on_registered(id),
            // W5, W6: the new model's check, its copy and its issue.
            Event::ModelPlanned { result } => self.workshop.model.on_planned(result),
            Event::PictureFitted { result } => self.workshop.model.on_fitted(result),
            // W8: a series' plan, for its window.
            Event::SeriesPlanned {
                target,
                kind,
                result,
            } => {
                if let Some(form) = &mut self.workshop.series {
                    form.on_planned(target, kind, result);
                }
                if let Some(form) = &mut self.collection.series {
                    form.on_planned(target, kind, result);
                }
            }
            Event::Art {
                art,
                side,
                partial,
                result,
            } => {
                let cache = if art.starts_with("avatar:") {
                    &mut self.a.avatars
                } else {
                    &mut self.collection.art
                };
                cache.on_answer(ctx, art, *side, *partial, result);
            }
            // The onboarding has these below; a new kind of answer has to be placed here.
            Event::NewPhrase(_) | Event::PhraseAccepted(_) => {}
            // The tokens screen's dialogs.
            Event::TokenFound { query, result } => self.tokens.on_found(query, result),
            // Item 2: the Workshop's reading, for its pages.
            Event::Workshop { ask, result } => self.workshop.on_read(ask, result),
            // The shared participation answers are handed over by `shared_event` above.
            Event::SharedExitReviewed(_, _)
            | Event::SharedExitPrepared(_, _)
            | Event::SharedProposalOpened(_, _)
            | Event::SharedProposalConsentSigned(_, _)
            | Event::SharedProposalFundingSigned(_, _)
            | Event::SharedStandbyPrepared(_, _)
            | Event::SharedRewardReviewed(_, _)
            | Event::SharedRewardPrepared(_, _)
            | Event::SharedCoinsDeclined(_, _) => {}
        }
    }

    fn on_snapshot(&mut self, ctx: &egui::Context, snapshot: &Snapshot) {
        fn open_wallet(snapshot: &Snapshot) -> Option<&str> {
            snapshot
                .wallets
                .iter()
                .find(|wallet| wallet.open)
                .map(|w| w.id.as_str())
        }
        if snapshot.vault != evolite_api::VaultState::Unlocked
            || self.snapshot.as_ref().is_some_and(|previous| {
                previous.network != snapshot.network
                    || open_wallet(previous) != open_wallet(snapshot)
            })
        {
            self.shared_exit = Default::default();
        }
        self.follow_open_wallet(snapshot);
        self.follow_wallet_screens(ctx, snapshot);
        self.name_unnamed(snapshot);
        self.notify_changes(ctx, snapshot);
        self.history.new_snapshot();
        self.contacts.on_snapshot(snapshot);
        self.receive.new_snapshot();
        self.snapshot = Some(snapshot.clone());
        // Shown with its default name until the rename lands — and always under
        // `--open`, which writes nothing (a wallet made by the core alone, e.g. a
        // live test's restore, has no name in the index).
        if let Some(s) = self.snapshot.as_mut() {
            screens::wallets::show_default_names(&mut s.wallets);
            demo_notes_in_language(s);
        }
        #[cfg(feature = "dev-tools")]
        self.dev_snapshot(ctx);
    }

    fn on_progress(&mut self, what: &str, fraction: f32) {
        match what {
            // "Hide" and "Unshield" share the pool's progress: one move at a time:
            // only the pool's own move, awaited by its flow — a top-up from the pool sent
            // from «Top up the identity» is that window's, and its answer is taken there.
            "shield" | "unshield" | "pool-top-up" | "shield-refund" | "shield-from-mixed" => {
                self.pool.on_progress(fraction)
            }
            // Which of the four steps of "Create an identity" the core is on.
            "identity" => self.create_identity.on_progress(fraction),
            // A creation from the pool: a timer, said as its steps.
            "identity-from-pool" => self.create_identity.on_pool_progress(fraction),
            // The onboarding has the rest below.
            _ => {}
        }
    }

    fn on_done(&mut self, ctx: &egui::Context, what: DoneWhat, result: &Answer, ask: Option<u64>) {
        match what {
            DoneWhat::ContactAlreadyAnswered => self.contacts.on_already_answered(ask, result),
            DoneWhat::Contact => {
                self.contacts.on_done(ask, result);
                self.send.on_contact_done(ask, result);
                if matches!(result, Err(CoreError::PrivateContact(evolite_api::PrivateContactError::Changed))) {
                    self.core.send(evolite_api::Command::RefreshContacts);
                }
            }
            DoneWhat::Proposal | DoneWhat::ProposalVote => self.proposals.done(what, ask, result),
            DoneWhat::AddressBook => self.send.on_book_done(result),
            DoneWhat::Profile => self.identity.on_profile_saved(ask, result),
            DoneWhat::Note => screens::activity::on_note_done(ctx, result),
            DoneWhat::TaxCategory => screens::activity_tax::on_tax_done(ctx, result),
            DoneWhat::Rebroadcast => screens::activity_resend::on_resend_done(ctx, result),
            // «Try again» / «Start over» on a file set aside.
            DoneWhat::LocalFile => self.on_local_file_done(ctx, result),
            DoneWhat::Gift => self.collection.on_gift_done(ask, result),
            DoneWhat::Unlock => self.unlock.on_answer(result),
            // Another wallet by its password: from "Open "…"" or the unlock screen.
            DoneWhat::Switch => match &mut self.switching {
                Some(form) => {
                    if form.on_done(result) {
                        self.switching = None;
                    }
                }
                None => self.unlock.on_answer(result),
            },
            // The resync is marked: evolite starts again with the same arguments and this
            // window closes. The new one waits for this one to let go of the folder.
            DoneWhat::Resync => {
                let marked = self
                    .settings
                    .resync
                    .as_mut()
                    .is_some_and(|form| form.on_done(result));
                if marked {
                    start_again(ctx);
                }
            }
            DoneWhat::Delete => self.on_delete_done(result),
            // Another wallet is gone (R-28): only its dialog closes, the open one stays.
            DoneWhat::DeleteOther => {
                if self
                    .settings
                    .delete
                    .as_mut()
                    .is_some_and(|form| form.on_done(result))
                {
                    self.settings.delete = None;
                }
            }
            // Step 2: an automatic copy's outcome is in the snapshot.
            DoneWhat::AutoBackup => {}
            // «Add a collection by id» / «Remove».
            DoneWhat::Collection => self.settings.on_collection(result),
            DoneWhat::Password => self.settings.on_password_changed(result),
            DoneWhat::PasswordEachSend => self.settings.on_password_each_send(result),
            DoneWhat::LargeSpend => self.settings.on_large_spend(result),
            DoneWhat::Wallet => self.on_rename_done(result),
            DoneWhat::CoreNode => self.settings.on_node_saved(result),
            DoneWhat::App => self.requests.on_answer(ask, result.clone()),
            DoneWhat::Disconnect => self.requests.on_disconnected(ask, result.clone()),
            DoneWhat::Keys => self.identity_keys.on_changed(ask, result.clone()),
            DoneWhat::KeysRead => {
                self.identity_keys.on_read(result.clone());
                // П2: Contacts' «Check again» is answered too.
                self.contacts.on_keys_read();
            }
            // The window whose request it answers (`ask`), only.
            DoneWhat::Resend => {
                if !self.identity_keys.on_resent(ask, result) {
                    self.contacts.on_resent(ask, result);
                }
            }
            DoneWhat::Shield | DoneWhat::Unshield | DoneWhat::PoolTopUp => {
                // UC-7: a top-up from the pool sent from «Top up the identity» is its own.
                if !(what == DoneWhat::PoolTopUp && self.identity.on_top_up_done(ask, result)) {
                    let done = screens::shielded::PoolMove::of(what);
                    self.pool.on_done(ask, done, result);
                }
                // A move ended, whoever took its answer — no progress left behind
                // that nothing will end.
                self.pool.settle_progress();
            }
            DoneWhat::Name => self.identity.on_name_done(ask, result),
            DoneWhat::Identity => self.on_identity_done(ask, result),
            DoneWhat::TopUp => {
                self.identity.on_top_up_done(ask, result);
            }
            DoneWhat::Contract => {
                self.workshop.new.on_done(ask, result);
            }
            DoneWhat::Series => self.on_series_done(ask, result),
            DoneWhat::FundAddress => self.fund_address.on_done(ask, result),
            // The onboarding has these below; a new kind of answer has to be placed here.
            DoneWhat::Create
            | DoneWhat::Lock
            | DoneWhat::Rescan
            | DoneWhat::Send
            | DoneWhat::WithdrawRewards
            | DoneWhat::BudgetProposal
            | DoneWhat::BudgetProposalDraft
            | DoneWhat::BudgetProposalConfig
            // The new snapshot shows what was read (its card is round 4's).
            | DoneWhat::AppBudgets
            | DoneWhat::ForgetApp => {}
            DoneWhat::Token => self.tokens.on_tracked(result),
            DoneWhat::SendToken => self.tokens.on_sent(ask, result),
            // T-2: «Claim» and «Buy».
            DoneWhat::ClaimToken => self.tokens.on_claimed(ask, result),
            DoneWhat::BuyToken => self.tokens.on_bought(ask, result),
            // T-3: an issuer action.
            DoneWhat::IssuerAction => self.tokens.on_issuer(ask, result),
        }
    }

    /// A file set aside read again or started over.
    fn on_local_file_done(&mut self, ctx: &egui::Context, result: &Answer) {
        let file = ctx.data_mut(|d| {
            let id = screens::set_aside::asked_id();
            let file = d.get_temp::<evolite_api::LocalFile>(id);
            d.remove::<evolite_api::LocalFile>(id);
            file
        });
        screens::set_aside::on_done(ctx, file, result);
        // Read again or started over: its banner goes now, before the next snapshot.
        if result.is_ok()
            && let Some(w) = self.snapshot.as_mut().and_then(|s| s.wallet.as_mut())
        {
            w.set_aside.retain(|s| Some(s.file) != file);
        }
    }

    /// The wallet is gone: both deletion forms close, the welcome screen follows.
    fn on_delete_done(&mut self, result: &Answer) {
        let mut gone = false;
        for form in [&mut self.settings.delete, &mut self.unlock.forgot]
            .into_iter()
            .flatten()
        {
            gone |= form.on_done(result);
        }
        if gone {
            self.settings.delete = None;
            self.unlock.forgot = None;
            self.screen = Screen::Welcome;
            // What belonged to the deleted wallet goes with it: the day its
            // phrase was checked, the identity chosen, the NFT issuers trusted. The
            // person's own choices (theme, auto-lock, switches) stay.
            self.settings.forget_wallet();
            self.chosen_identity = None;
            self.collection.trusted.clear();
        }
    }

    /// A wallet renamed.
    fn on_rename_done(&mut self, result: &Answer) {
        if self
            .settings
            .rename
            .as_mut()
            .is_some_and(|form| form.on_done(result))
            && let Some(form) = self.settings.rename.take()
            && let Some(snapshot) = self.snapshot.as_mut()
        {
            // Saved: shown now, not with the core's next snapshot.
            form.show_saved(&mut snapshot.wallets);
        }
    }

    fn on_identity_done(&mut self, ask: Option<u64>, result: &Answer) {
        // Made (analyst-44): Identity shows it chosen, with its banner;
        // the form starts empty for the next one.
        if self.create_identity.on_done(ask, result) {
            let before = self.create_identity.before.take();
            // UC-5: the contested name typed, to claim on Identity now.
            let claim = self.create_identity.claim.take();
            self.create_identity = Default::default();
            self.identity.on_created(before);
            self.identity.claim_after = claim;
            if self.screen == Screen::CreateIdentity {
                self.screen = Screen::Identity;
            }
        }
    }

    fn on_series_done(&mut self, ask: Option<u64>, result: &Answer) {
        let taken = self.workshop.model.on_done(ask, result)
            || self
                .workshop
                .series
                .as_mut()
                .is_some_and(|form| form.on_done(ask, result));
        // W10: a series on one copy, from the Collection's card.
        if !taken && let Some(form) = &mut self.collection.series {
            form.on_done(ask, result);
        }
    }
}

#[cfg(all(test, demo_core, feature = "dev-tools"))]
#[path = "../../../../tests/reliability/ui_races/route.rs"]
mod ui_races_route;

#[cfg(all(test, demo_core, feature = "dev-tools"))]
mod shared_exit_events_tests {
    use super::*;
    #[test]
    fn shared_exit_snapshot_invalidates_a_signed_reply_in_the_same_batch() {
        let (_turn, mut kit) = super::super::ui_tests::demo_app("masternode-share", "en");
        kit.run_steps(5);
        let ctx = kit.ctx.clone();
        let app = kit.state_mut();
        let original = app.snapshot.clone().unwrap();
        for lock in [true, false] {
            app.hand_over(&ctx, &Event::Snapshot(Box::new(original.clone())));
            let ask = 479;
            let file =
                std::env::temp_dir().join(format!("exit-late-{}-{lock}.hex", std::process::id()));
            app.shared_exit.arm_for_test(ask, file.clone());
            let mut changed = original.clone();
            if lock {
                changed.vault = evolite_api::VaultState::Locked;
            } else {
                changed
                    .wallets
                    .iter_mut()
                    .find(|w| w.open)
                    .unwrap()
                    .id
                    .push_str("-other");
            }
            app.hand_over(&ctx, &Event::Snapshot(Box::new(changed)));
            app.hand_over(
                &ctx,
                &Event::SharedExitPrepared(ask, Ok(evolite_api::SharedExitFile(vec![1]))),
            );
            assert!(app.shared_exit.cleared_for_test() && !file.exists());
        }
    }
}

#[cfg(all(test, demo_core, feature = "dev-tools"))]
mod send_events_tests {
    use super::*;
    use crate::app::ui_tests::{demo_app, wait_for};
    use evolite_api::{Command, Password, SentPayment, VaultState};

    // Start at the boundary between dispatch and delivery.
    fn pending_success(app: &mut App) -> Event {
        app.send.last_payment += 1;
        app.send.waiting = 1;
        app.send.sent_to = "old recipient".into();
        Event::Sent {
            id: app.send.last_payment,
            result: Ok(SentPayment {
                txid: "delayed payment".into(),
                amount: 60_000_000,
                fee: 1234,
                relayed: true,
            }),
        }
    }

    #[test]
    fn send_ignores_a_late_success_after_switching_wallets() {
        let (_turn, mut kit) = demo_app("send", "en");
        let ctx = kit.ctx.clone();
        let app = kit.state_mut();
        let snapshot = app.snapshot.as_ref().unwrap();
        let other = snapshot
            .wallets
            .iter()
            .find(|w| !w.open)
            .unwrap()
            .id
            .clone();
        let late = pending_success(app);
        // The demo worker performs the switch before the old answer arrives.
        app.core.send(Command::SwitchWallet {
            id: other.clone(),
            password: Some(Password::new("demo".into())),
        });
        wait_for(&mut kit, "second wallet open", |k| {
            let snapshot = k.state().snapshot.as_ref().unwrap();
            snapshot.vault == VaultState::Unlocked
                && snapshot.wallets.iter().any(|w| w.open && w.id == other)
        });
        let app = kit.state_mut();
        assert!(app.screen == Screen::Send && app.send.result.is_none());
        app.send.note = "unrelated draft".into();
        app.hand_over(&ctx, &late);
        assert!(
            app.send.result.is_none(),
            "previous wallet's success reached Send"
        );
        assert_eq!((app.send.waiting, app.send.last_answered), (0, 0));
        assert_eq!(app.send.note, "unrelated draft");
        assert!(app.send.sent_to.is_empty() && !app.send.confirming);
    }

    #[test]
    fn returning_from_add_wallet_still_accepts_the_same_wallets_reply() {
        let (_turn, mut kit) = demo_app("send", "en");
        let ctx = kit.ctx.clone();
        let app = kit.state_mut();
        let original = app.snapshot.clone().unwrap();
        let late = pending_success(app);
        // "Add wallet" has no open entry until the user returns or opens another one.
        let mut adding = original.clone();
        for wallet in &mut adding.wallets {
            wallet.open = false;
        }
        adding.adding_wallet = true;
        adding.vault = VaultState::NoWallet;
        adding.wallet = None;
        app.hand_over(&ctx, &Event::Snapshot(Box::new(adding)));
        app.hand_over(&ctx, &Event::Snapshot(Box::new(original)));
        assert_eq!(app.send.waiting, 1);
        app.hand_over(&ctx, &late);
        assert_eq!(app.send.waiting, 0);
        assert_eq!(app.send.last_answered, app.send.last_payment);
        assert!(
            matches!(&app.send.result, Some(Ok(paid)) if paid.txid == "delayed payment" && paid.fee == 1234)
        );
    }
}

//! The commands: which operation each one is, and the answer it gets.

use super::ops::series_ops::Start;
use super::*;

/// What a spend that takes the identity says while another holds it: the words its own start
/// says, now said before the password.
fn busy_refusal(op: &Spend) -> CoreError {
    match op {
        Spend::CreateIdentity { .. }
        | Spend::CreateIdentityFromPool { .. }
        | Spend::CreateIdentityFromMixed { .. }
        | Spend::ResumeIdentity => {
            CoreError::NotAvailable(tr!("An identity is already being made").into())
        }
        Spend::TopUpIdentity { .. }
        | Spend::TopUpFromMixed { .. }
        | Spend::ResumeTopUp
        | Spend::AddName { .. }
        | Spend::FundAddress { .. }
        | Spend::ResumeFundAddress { .. } => {
            CoreError::NotAvailable(tr!("An identity is already being made or topped up").into())
        }
        _ => ops::identity_keys::identity_busy(),
    }
}

impl Real {
    /// A spend past [`Real::spend_gate`], answered as each operation always was.
    #[allow(
        clippy::cognitive_complexity,
        clippy::too_many_lines,
        reason = "kept as one piece when the rule came in; split it when it next changes"
    )]
    async fn spend(&mut self, op: Spend, password: Option<Password>) -> (Option<Event>, bool) {
        let event = match op {
            Spend::CreateProposal {
                resume,
                question,
                fund_understood,
            } => {
                let result = self
                    .create_proposal(question, fund_understood, resume)
                    .await;
                if result.is_ok() {
                    return (None, true);
                }
                Event::Done {
                    what: DoneWhat::Proposal,
                    result,
                    ask: self.spend_ask,
                }
            }
            Spend::ProposalVote {
                proposal_id,
                choice,
                nodes,
                last_ok,
            } => {
                let result = self
                    .start_proposal_vote(proposal_id, choice, nodes, last_ok, password.as_ref())
                    .await;
                if result.is_ok() {
                    return (None, false);
                }
                Event::Done {
                    what: DoneWhat::ProposalVote,
                    result,
                    ask: self.spend_ask,
                }
            }
            Spend::CreateBudgetProposal { draft, ticket } => {
                let result = self.create_budget_proposal(draft, ticket).await;
                if result.is_ok() {
                    return (None, true);
                }
                Event::Done {
                    what: DoneWhat::BudgetProposal,
                    result,
                    ask: self.spend_ask,
                }
            }
            Spend::WithdrawRewards {
                pro_tx,
                amount,
                to,
                review,
            } => match self.withdraw_rewards(pro_tx, amount, to, review) {
                Ok(()) => return (None, false),
                Err(error) => Event::RewardWithdrawalResult {
                    document_id: None,
                    result: Err(error),
                    ask: self.spend_ask,
                },
            },
            Spend::Send {
                id,
                from,
                to,
                amount,
                note,
                rate,
                coins,
                fee_rate,
                fee_shown,
            } => {
                // With the advanced features off, the normal rate, whatever
                // the form sent.
                let fee_rate = fee_rate.filter(|_| self.advanced_features);
                let credits = from == Source::Credits;
                match self
                    .send(
                        id,
                        from,
                        &to,
                        amount,
                        (note, rate, coins),
                        (fee_rate, fee_shown),
                    )
                    .await
                {
                    // The answer comes from the broadcast task.
                    Ok(()) => {
                        // Credits sent — a withdrawal's document is read back in a
                        // minute, not at the next ten-minute pass. To a name or a Platform
                        // address that pass finds no withdrawal on its way and keeps ten.
                        if credits {
                            let soon = std::time::Instant::now() + WITHDRAWAL_EVERY;
                            self.history_next = self.history_next.map(|due| due.min(soon));
                        }
                        return (None, true);
                    }
                    Err(e) => Event::Sent { id, result: Err(e) },
                }
            }
            Spend::SendMany {
                id,
                recipients,
                note,
                rate,
                coins,
                fee_rate,
                fee_shown,
            } => {
                let fee_rate = fee_rate.filter(|_| self.advanced_features);
                match self
                    .send_many(id, recipients, (note, rate, coins), (fee_rate, fee_shown))
                    .await
                {
                    Ok(()) => return (None, true),
                    Err(e) => Event::Sent { id, result: Err(e) },
                }
            }
            Spend::SendMixed {
                id,
                to,
                amount,
                note,
                rate,
                accept_excess,
            } => match self
                .send_mixed(id, &to, amount, (note, rate, accept_excess))
                .await
            {
                Ok(()) => return (None, true),
                Err(e) => Event::Sent { id, result: Err(e) },
            },
            Spend::CreateIdentity { name, top_up } => {
                match self.create_identity(name.as_deref(), top_up).await {
                    // The answer comes from the background task.
                    Ok(()) => return (None, true),
                    Err(e) => Event::Done {
                        what: DoneWhat::Identity,
                        result: Err(e),
                        ask: None,
                    },
                }
            }
            // Privately, from the pool; progress as the pool's moves report it.
            Spend::CreateIdentityFromPool { name, exit } => {
                match self.create_identity_from_pool(name.as_deref(), exit).await {
                    Ok(()) => Event::Progress {
                        what: "identity-from-pool",
                        fraction: 0.0,
                    },
                    Err(e) => Event::Done {
                        what: DoneWhat::Identity,
                        result: Err(e),
                        ask: None,
                    },
                }
            }
            // A refused creation's money back into the pool.
            // Fully mixed coins to Platform.
            Spend::CreateIdentityFromMixed {
                name,
                amount,
                accept_excess,
            } => match self
                .create_identity_from_mixed(name.as_deref(), amount, accept_excess)
                .await
            {
                Ok(()) => return (None, true),
                Err(e) => Event::Done {
                    what: DoneWhat::Identity,
                    result: Err(e),
                    ask: None,
                },
            },
            Spend::TopUpFromMixed {
                amount,
                accept_excess,
            } => match self.top_up_from_mixed(amount, accept_excess).await {
                Ok(()) => return (None, true),
                Err(e) => Event::Done {
                    what: DoneWhat::TopUp,
                    result: Err(e),
                    ask: None,
                },
            },
            Spend::ShieldFromMixed {
                amount,
                accept_excess,
            } => match self.shield_from_mixed(amount, accept_excess).await {
                Ok(()) => Event::Progress {
                    what: "shield-from-mixed",
                    fraction: 0.0,
                },
                Err(e) => Event::Done {
                    what: DoneWhat::Shield,
                    result: Err(e),
                    ask: None,
                },
            },
            Spend::ShieldRefund => match self.shield_refund() {
                Ok(()) => Event::Progress {
                    what: "shield-refund",
                    fraction: 0.0,
                },
                Err(e) => Event::Done {
                    what: DoneWhat::Shield,
                    result: Err(e),
                    ask: None,
                },
            },
            Spend::ResumeIdentity => match self.resume_identity().await {
                Ok(()) => return (None, true),
                Err(e) => Event::Done {
                    what: DoneWhat::Identity,
                    result: Err(e),
                    ask: None,
                },
            },
            Spend::Shield { from, amount } => match self.shield(from, amount) {
                Ok(()) => Event::Progress {
                    what: "shield",
                    fraction: 0.0,
                },
                Err(e) => Event::Done {
                    what: DoneWhat::Shield,
                    result: Err(e),
                    ask: None,
                },
            },
            Spend::SendToken {
                token_id,
                to,
                amount,
            } => match self.send_token(token_id, to, amount) {
                // The answer comes from the background task.
                Event::Progress { .. } => return (None, true),
                refused => refused,
            },
            Spend::ClaimToken {
                token_id,
                scheduled,
            } => match self.claim_token(token_id, scheduled) {
                Event::Progress { .. } => return (None, true),
                refused => refused,
            },
            Spend::BuyToken {
                token_id,
                count,
                agreed,
            } => match self.buy_token(token_id, count, agreed) {
                Event::Progress { .. } => return (None, true),
                refused => refused,
            },
            Spend::IssuerAction { token_id, op } => match self.issuer_action(token_id, op) {
                Event::Progress { .. } => return (None, true),
                refused => refused,
            },
            // A contract of the wallet's own.
            Spend::RegisterContract {
                identity,
                draft,
                fee_max,
            } => match self.register_contract(identity, draft, fee_max) {
                Ok(()) => return (None, true),
                Err(e) => Event::Done {
                    what: DoneWhat::Contract,
                    result: Err(e),
                    ask: None,
                },
            },
            // A «Workshop» series, new or continued.
            Spend::NftBatch {
                target,
                kind,
                fee_max,
            } => match self.run_series(Start::New(target, kind), fee_max) {
                Ok(()) => return (None, true),
                Err(e) => Event::Done {
                    what: DoneWhat::Series,
                    result: Err(e),
                    ask: None,
                },
            },
            Spend::ContinueSeries { id, fee_max } => {
                match self.run_series(Start::Continue(id), fee_max) {
                    Ok(()) => return (None, true),
                    Err(e) => Event::Done {
                        what: DoneWhat::Series,
                        result: Err(e),
                        ask: None,
                    },
                }
            }
            Spend::CreateModel {
                identity,
                contract,
                model,
                mint,
                fee_max,
            } => match self.run_series(
                Start::Model {
                    identity,
                    contract,
                    model,
                    mint,
                },
                fee_max,
            ) {
                Ok(()) => return (None, true),
                Err(e) => Event::Done {
                    what: DoneWhat::Series,
                    result: Err(e),
                    ask: None,
                },
            },
            Spend::GiftNft { .. } => Event::Done {
                what: DoneWhat::Gift,
                result: Err(CoreError::NotAvailable(NO_GIFTS.into())),
                ask: None,
            },
            Spend::AddContact { name, terms } => match self.add_contact(&name, terms) {
                Ok(()) => return (None, false),
                Err(e) => Event::Done {
                    what: DoneWhat::Contact,
                    result: Err(e),
                    ask: None,
                },
            },
            Spend::AcceptContact { terms } => match self.contact_job(ContactJob::Accept(terms)) {
                Ok(()) => return (None, false),
                Err(e) => Event::Done {
                    what: DoneWhat::Contact,
                    result: Err(e),
                    ask: None,
                },
            },
            Spend::SaveProfile {
                display,
                about,
                avatar_url,
            } => match self.save_profile(display, about, avatar_url) {
                Ok(()) => return (None, false),
                Err(e) => Event::Done {
                    what: DoneWhat::Profile,
                    result: Err(e),
                    ask: None,
                },
            },
            Spend::TopUpIdentity { amount } => match self.top_up_identity(amount).await {
                // The answer comes from the background task.
                Ok(()) => return (None, true),
                Err(e) => Event::Done {
                    what: DoneWhat::TopUp,
                    result: Err(e),
                    ask: None,
                },
            },
            Spend::ResumeTopUp => match self.resume_top_up() {
                Ok(()) => return (None, true),
                Err(e) => Event::Done {
                    what: DoneWhat::TopUp,
                    result: Err(e),
                    ask: None,
                },
            },
            // The answer comes from the background task.
            Spend::FundAddress { amount } => match self.fund_address(amount).await {
                Ok(()) => return (None, true),
                Err(e) => Event::Done {
                    what: DoneWhat::FundAddress,
                    result: Err(e),
                    ask: None,
                },
            },
            Spend::ResumeFundAddress {
                lock,
                address,
                locked,
            } => match self.resume_fund_address(&lock, &address, locked).await {
                Ok(()) => return (None, true),
                Err(e) => Event::Done {
                    what: DoneWhat::FundAddress,
                    result: Err(e),
                    ask: None,
                },
            },
            Spend::Unshield { amount } => match self.unshield(amount) {
                Ok(()) => Event::Progress {
                    what: "unshield",
                    fraction: 0.0,
                },
                Err(e) => Event::Done {
                    what: DoneWhat::Unshield,
                    result: Err(e),
                    ask: None,
                },
            },
            Spend::UnshieldToCore { amount } => match self.unshield_to_core(amount) {
                Ok(()) => Event::Progress {
                    what: "unshield",
                    fraction: 0.0,
                },
                Err(e) => Event::Done {
                    what: DoneWhat::Unshield,
                    result: Err(e),
                    ask: None,
                },
            },
            Spend::TopUpFromPool { amount } => match self.top_up_from_pool(amount) {
                Ok(()) => Event::Progress {
                    what: "pool-top-up",
                    fraction: 0.0,
                },
                Err(e) => Event::Done {
                    what: DoneWhat::PoolTopUp,
                    result: Err(e),
                    ask: None,
                },
            },
            Spend::AddName {
                name,
                contest_fund,
                link,
            } => match self.add_name(&name, contest_fund, link).await {
                Ok(()) => return (None, true),
                Err(e) => Event::Done {
                    what: DoneWhat::Name,
                    result: Err(e),
                    ask: None,
                },
            },
            // A name given up.
            Spend::GiveUpName {
                label,
                document_id,
                close,
                close_confirmed,
            } => match self
                .give_up_name(label, document_id, close, close_confirmed)
                .await
            {
                Ok(()) => return (None, true),
                Err(e) => Event::Done {
                    what: DoneWhat::Name,
                    result: Err(e),
                    ask: None,
                },
            },
            // The claim's link alone.
            Spend::SetNameLink { label, url } => match self.set_name_link(label, url).await {
                Ok(()) => return (None, true),
                Err(e) => Event::Done {
                    what: DoneWhat::Name,
                    result: Err(e),
                    ask: None,
                },
            },
            Spend::UpdateKeys {
                identity,
                add,
                disable,
            } => match self.update_keys(identity, add, disable) {
                Ok(()) => return (None, true),
                Err(e) => Event::Done {
                    what: DoneWhat::Keys,
                    result: Err(e),
                    ask: None,
                },
            },
            Spend::ResendRequests { identity, contact } => {
                match self.resend_requests(identity, contact) {
                    Ok(()) => return (None, true),
                    Err(e) => Event::Done {
                        what: DoneWhat::Resend,
                        result: Err(e),
                        ask: None,
                    },
                }
            }
            Spend::DisconnectApp { id } => match self.disconnect_app(&id) {
                Ok(()) => return (None, true),
                Err(e) => Event::Done {
                    what: DoneWhat::Disconnect,
                    result: Err(e),
                    ask: None,
                },
            },
            Spend::ApproveApp { id, grant } => match self.answer_app(id, true, grant) {
                // The answer comes from the background task.
                Ok(true) => return (None, true),
                Ok(false) => Event::Done {
                    what: DoneWhat::App,
                    result: Ok(()),
                    ask: None,
                },
                Err(e) => Event::Done {
                    what: DoneWhat::App,
                    result: Err(e),
                    ask: None,
                },
            },
        };
        (Some(event), true)
    }

    /// A spend through the one gate: refused, it is answered as the operation's own
    /// failure, and nothing of it was checked, locked or signed.
    async fn handle_spend(
        &mut self,
        op: Spend,
        password: Option<Password>,
        large_confirmed: bool,
    ) -> (Option<Event>, bool) {
        if let Spend::CreateProposal {
            question,
            fund_understood,
            ..
        } = &op
            && let Err(error) = ops::proposals::validate(question, *fund_understood)
        {
            return (Some(op.refused(error)), false);
        }
        if !op.enabled_on(crate::network::current()) {
            if matches!(op, Spend::CreateBudgetProposal { .. }) {
                let error = CoreError::BudgetProposal(BudgetProposalError::DisabledOnMainnet);
                return (Some(op.refused(error)), false);
            }
            return (
                Some(op.refused(CoreError::NotAvailable(
                    tr!("Reward withdrawals are unavailable on this network.").into(),
                ))),
                false,
            );
        }
        if let Spend::CreateBudgetProposal { draft, ticket } = &op
            && let Err(error) = self.check_budget_proposal(draft, ticket).await
        {
            return (Some(op.refused(error)), true);
        }
        // On mainnet, more than the threshold without the tick is
        // refused first — no password looked at, nothing counted, nothing locked.
        if !large_confirmed && self.large_unconfirmed(&op).await {
            return (Some(op.refused(CoreError::LargeSpendNotConfirmed)), true);
        }
        // One change of the identity at a time (the review's): every spend that takes it
        // is refused before the password while another holds it, in the words its own start would
        // have said.
        if op.takes_identity() && self.identity_busy.is_busy() {
            return (Some(op.refused(busy_refusal(&op))), true);
        }
        // An asset lock the coins cannot make (SPV Б2, item 3) is refused before the
        // password is even looked at: no password typed in vain.
        if let Err(why) = self.lock_coins_before_password(&op).await {
            return (Some(op.refused(why)), true);
        }
        // A key change the identity cannot take is refused before the password.
        if let Spend::UpdateKeys {
            identity,
            add,
            disable,
        } = &op
            && let Some(why) = self.key_update_refused(identity, add, disable).await
        {
            return (Some(op.refused(why)), true);
        }
        // UC-2: too many rows, or «All» twice, before the password.
        if let Spend::SendMany { recipients, .. } = &op
            && let Some(why) = super::ops::core::many_refused(recipients)
        {
            return (Some(op.refused(why)), true);
        }
        // A rate out of bounds is refused before the password.
        if let Spend::Send {
            fee_rate: Some(rate),
            ..
        }
        | Spend::SendMany {
            fee_rate: Some(rate),
            ..
        } = &op
            && evolite_api::fee_choice::refused(*rate)
        {
            return (Some(op.refused(fee_rate_refusal())), true);
        }
        // Voting opens the counted vault once in voting_signers, as for DPNS votes.
        if !matches!(op, Spend::ProposalVote { .. })
            && let Err(why) = self
                .spend_gate(password.as_ref(), op.asks_password_always())
                .await
        {
            return (Some(op.refused(why)), true);
        }
        if self.has_price_quote(&op) {
            self.prices.begin(&op, now());
        }
        let (event, changed) = self.spend(op, password).await;
        if let Some(event) = &event {
            self.prices.finish(event);
        }
        (event, changed)
    }

    /// The answer to `Command::GiveUpChoices`: none when the choices are being read,
    /// the refusal as the event when they cannot be asked for; no snapshot change either way.
    fn give_up_choices_event(&self, ask: u64, label: String) -> (Option<Event>, bool) {
        match self.give_up_choices(ask, label.clone()) {
            Ok(()) => (None, false),
            Err(e) => (
                Some(Event::GiveUpChoices {
                    ask,
                    label,
                    result: Err(e),
                }),
                true,
            ),
        }
    }

    /// Shared-masternode participation commands answer with an event; every other command is
    /// returned unchanged to [`Self::handle`].
    #[allow(
        clippy::too_many_lines,
        clippy::result_large_err,
        reason = "one match keeps the shared participation routes in command order beside their events; the unhandled command passes unchanged to handle"
    )]
    async fn shared_command(&mut self, command: Command) -> Result<Event, Command> {
        Ok(match command {
            Command::ReviewSharedExit {
                ask,
                pro_tx,
                share_index,
                fee,
            } => Event::SharedExitReviewed(
                ask,
                async {
                    let id = self.unlocked.as_ref().ok_or_else(locked)?.id;
                    let wallet = loaded(&self.chain, &id).await?;
                    self.chain
                        .review_shared_exit(&wallet, &pro_tx, share_index, fee)
                        .await
                        .map_err(CoreError::Shared)
                }
                .await,
            ),
            Command::PrepareSharedExit {
                ask,
                approved,
                password,
            } => Event::SharedExitPrepared(
                ask,
                async {
                    let id = self.unlocked.as_ref().ok_or_else(locked)?.id;
                    self.checked_vault(&password).await?;
                    let wallet = loaded(&self.chain, &id).await?;
                    let keys = self
                        .unlocked
                        .as_ref()
                        .and_then(|u| u.keys.as_ref())
                        .ok_or_else(locked)?;
                    self.chain
                        .prepare_shared_exit(&wallet, keys, &approved)
                        .await
                        .map_err(CoreError::Shared)
                }
                .await,
            ),
            Command::OpenSharedProposal { ask, path } => Event::SharedProposalOpened(
                ask,
                async {
                    let id = self.unlocked.as_ref().ok_or_else(locked)?.id;
                    let wallet = loaded(&self.chain, &id).await?;
                    self.chain
                        .open_shared_proposal(&wallet, &path)
                        .await
                        .map_err(CoreError::Shared)
                }
                .await,
            ),
            Command::SignSharedConsent {
                ask,
                path,
                approved,
                password,
            } => Event::SharedProposalConsentSigned(
                ask,
                async {
                    let id = self.unlocked.as_ref().ok_or_else(locked)?.id;
                    self.checked_vault(&password).await?;
                    let wallet = loaded(&self.chain, &id).await?;
                    let keys = self
                        .unlocked
                        .as_ref()
                        .and_then(|u| u.keys.as_ref())
                        .ok_or_else(locked)?;
                    self.chain
                        .sign_shared_consent(&wallet, keys, &path, &approved)
                        .await
                        .map_err(CoreError::Shared)
                }
                .await,
            ),
            Command::SignSharedFunding {
                ask,
                path,
                approved,
                password,
            } => Event::SharedProposalFundingSigned(
                ask,
                async {
                    let id = self.unlocked.as_ref().ok_or_else(locked)?.id;
                    self.checked_vault(&password).await?;
                    let wallet = loaded(&self.chain, &id).await?;
                    let keys = self
                        .unlocked
                        .as_ref()
                        .and_then(|u| u.keys.as_ref())
                        .ok_or_else(locked)?;
                    self.chain
                        .sign_shared_funding(&wallet, keys, &path, &approved)
                        .await
                        .map_err(CoreError::Shared)
                }
                .await,
            ),
            Command::PrepareSharedStandby {
                ask,
                pro_tx,
                share_index,
                fee,
                password,
            } => Event::SharedStandbyPrepared(
                ask,
                async {
                    let id = self.unlocked.as_ref().ok_or_else(locked)?.id;
                    self.checked_vault(&password).await?;
                    let wallet = loaded(&self.chain, &id).await?;
                    let keys = self
                        .unlocked
                        .as_ref()
                        .and_then(|u| u.keys.as_ref())
                        .ok_or_else(locked)?;
                    self.chain
                        .prepare_shared_standby(&wallet, keys, &pro_tx, share_index, fee)
                        .await
                        .map_err(CoreError::Shared)
                }
                .await,
            ),
            Command::ReviewSharedReward {
                ask,
                pro_tx,
                share_index,
                reward_address,
            } => Event::SharedRewardReviewed(
                ask,
                async {
                    let id = self.unlocked.as_ref().ok_or_else(locked)?.id;
                    let wallet = loaded(&self.chain, &id).await?;
                    self.chain
                        .review_shared_reward(&wallet, &pro_tx, share_index, &reward_address)
                        .await
                        .map_err(CoreError::Shared)
                }
                .await,
            ),
            Command::PrepareSharedReward {
                ask,
                approved,
                password,
            } => Event::SharedRewardPrepared(
                ask,
                async {
                    let id = self.unlocked.as_ref().ok_or_else(locked)?.id;
                    self.checked_vault(&password).await?;
                    let wallet = loaded(&self.chain, &id).await?;
                    let keys = self
                        .unlocked
                        .as_ref()
                        .and_then(|u| u.keys.as_ref())
                        .ok_or_else(locked)?;
                    self.chain
                        .prepare_shared_reward(&wallet, keys, &approved)
                        .await
                        .map_err(CoreError::Shared)
                }
                .await,
            ),
            Command::DeclineSharedCoins {
                ask,
                coins,
                password,
            } => Event::SharedCoinsDeclined(
                ask,
                async {
                    let id = self.unlocked.as_ref().ok_or_else(locked)?.id;
                    self.checked_vault(&password).await?;
                    let wallet = loaded(&self.chain, &id).await?;
                    let keys = self
                        .unlocked
                        .as_ref()
                        .and_then(|u| u.keys.as_ref())
                        .ok_or_else(locked)?;
                    let mut set = std::collections::BTreeSet::new();
                    for coin in &coins {
                        let outpoint =
                            coin.parse::<key_wallet::dashcore::OutPoint>()
                                .map_err(|_| {
                                    CoreError::Shared(evolite_api::SharedError::InvalidCoinOutpoint)
                                })?;
                        set.insert(outpoint);
                    }
                    self.chain
                        .decline_shared_reserved(&wallet, keys, &set, (None, None))
                        .await
                        .map(|_| ())
                        .map_err(CoreError::Shared)
                }
                .await,
            ),
            other => return Err(other),
        })
    }

    async fn reveal_phrase(&mut self, password: Password, wallet: Option<String>) -> Event {
        // Counted as the unlock is, for the wallet whose phrase it is: no
        // guessing another wallet's password from an open one without the pause. Only
        // from an open wallet (r1 note).
        let opened = match wallet.filter(|id| *id != self.wallet) {
            _ if self.unlocked.is_none() => Err(locked()),
            Some(id) => self.open_other_counted(&id, &password).await,
            None => self.open_vault_counted(&password).await,
        };
        // With its BIP-39 passphrase (empty: none, and no line for it).
        let result = opened.map(|(_, secret)| {
            Phrase::with_passphrase(
                secret
                    .phrase
                    .split_whitespace()
                    .map(str::to_owned)
                    .collect(),
                passphrase::Passphrase::new(secret.passphrase.to_string()),
            )
        });
        Event::PhraseRevealed(result)
    }

    #[allow(
        clippy::too_many_lines,
        clippy::cognitive_complexity,
        reason = "kept as one piece when the rule came in; split it when it next changes"
    )]
    pub(super) async fn handle(&mut self, command: Command) -> (Option<Event>, bool) {
        let command = match self.shared_command(command).await {
            Ok(event) => return (Some(event), true),
            Err(command) => command,
        };
        let event = match command {
            command @ (Command::BudgetRead { .. }
            | Command::BudgetRefresh { .. }
            | Command::BudgetStop { .. }
            | Command::BudgetVotePreview { .. }
            | Command::BudgetVote { .. }
            | Command::BudgetProposalPreview { .. }
            | Command::BudgetProposalRetry { .. }
            | Command::BudgetProposalDiscardDraft { .. }
            | Command::BudgetProposalSetSubmitConfig { .. }
            | Command::BudgetProposalCheckRpc { .. }) => {
                return (self.budget_command(command).await, true);
            }
            Command::NewPhrase { words } => return self.new_phrase(words),
            Command::UsePhrase { phrase, dashpay } => {
                return self.use_phrase(phrase, dashpay).await;
            }
            Command::CreateWallet { .. } if self.leftovers => Event::Done {
                what: DoneWhat::Create,
                result: Err(CoreError::NotAvailable(LEFTOVERS.into())),
                ask: None,
            },
            Command::CreateWallet {
                password,
                passphrase,
            } => Event::Done {
                what: DoneWhat::Create,
                result: self.create(&password, passphrase.as_ref()).await,
                ask: None,
            },
            Command::Unlock { password } => Event::Done {
                what: DoneWhat::Unlock,
                result: self.unlock_counted(&password).await,
                ask: None,
            },
            Command::Lock => Event::Done {
                what: DoneWhat::Lock,
                result: self.lock().await,
                ask: None,
            },
            Command::AutoLock { after_secs } => {
                self.auto_lock = after_secs.map(Duration::from_secs);
                self.last_touch = tokio::time::Instant::now();
                return (None, false);
            }
            Command::Touch => {
                self.last_touch = tokio::time::Instant::now();
                return (None, false);
            }
            Command::CoreNode { address } => return self.core_node(address).await,
            Command::FiatRate { currency } => {
                self.fiat_rate(currency);
                return (None, true);
            }
            Command::CheckUpdate { on } => {
                self.check_update(on);
                return (None, true);
            }
            Command::ReceiveAddress { fresh } => {
                self.fresh_receive = fresh;
                // The next snapshot takes the address again.
                self.receive_address = None;
                return (None, true);
            }
            Command::ChangePassword { old, new } => Event::Done {
                what: DoneWhat::Password,
                result: self.change_password(&old, &new).await,
                ask: None,
            },
            Command::RevealPhrase { password, wallet } => {
                self.reveal_phrase(password, wallet).await
            }
            Command::SignMessage {
                address,
                message,
                password,
            } => Event::MessageSigned(self.sign_message(&address, &message, &password).await),
            Command::ExportXpub { password } => Event::Xpub(self.export_xpub(&password).await),
            Command::RevealIdentityKey {
                identity,
                key_id,
                password,
            } => Event::IdentityKeyRevealed(
                self.reveal_identity_key(&identity, key_id, &password).await,
            ),
            Command::ResolveName { name } => return self.resolve_name(name).await,
            Command::SuggestNames { prefix, seq } => {
                return (self.suggest_names(prefix, seq), false);
            }
            Command::AdvancedFeatures { on } => {
                // A locked wallet keeps it off; with none on this
                // computer, or one added from an open wallet, there is nothing locked.
                let on = on && self.advanced_allowed();
                if on != self.advanced_features {
                    crate::diag::record(crate::diag::Record::AdvancedFeatures { on });
                }
                self.advanced_features = on;
                return (None, true);
            }
            Command::StrangerPictures { on } => {
                self.stranger_pictures(on);
                return (None, false);
            }
            Command::Vote {
                ask,
                contest,
                choice,
                nodes,
                last_ok,
                password,
            } => {
                self.start_vote(ask, contest, choice, nodes, last_ok, password)
                    .await;
                return (None, false);
            }
            Command::ReadVotingContests { ask } => {
                let chain = self.chain.clone();
                let out = self.out.clone();
                tokio::spawn(async move {
                    let (contests, partial) = chain
                        .voting_contests()
                        .await
                        .unwrap_or_else(|_| (Vec::new(), true));
                    let _ = out.send(Event::VotingContestsRead {
                        ask,
                        contests,
                        partial,
                    });
                });
                return (None, false);
            }
            Command::ReadMasternodeUpdate { ask, pro_tx } => {
                let result = self.read_masternode_update(&pro_tx).await;
                Event::MasternodeUpdateRead {
                    ask,
                    pro_tx,
                    result,
                }
            }
            Command::ReadProposals {
                ask,
                ended,
                after,
                refresh,
            } => {
                self.read_proposals(ask, ended, after, refresh);
                return (None, false);
            }
            Command::ReadProposalVotes {
                ask,
                proposal_id,
                closed,
            } => {
                self.read_proposal_votes(ask, proposal_id, closed);
                return (None, false);
            }
            Command::ReadNodeVotes { ask, nodes } => {
                self.read_node_votes(ask, nodes);
                return (None, false);
            }
            Command::AddVotingKey { wif } => {
                Event::VotingKeyChanged(self.add_voting_key(&wif).await)
            }
            Command::RemoveVotingKey { address } => {
                self.revoke_budget_voter(&address).await;
                Event::VotingKeyChanged(self.remove_voting_key(&address))
            }
            Command::ReadContenderLink { ask, owner, label } => {
                let chain = self.chain.clone();
                let out = self.out.clone();
                tokio::spawn(async move {
                    let link = match Identifier::from_string(&owner, Encoding::Base58) {
                        Ok(id) => chain
                            .contender_link(&id, &label)
                            .await
                            .unwrap_or(ContenderLink::Unread),
                        Err(_) => ContenderLink::Unread,
                    };
                    let _ = out.send(Event::ContenderLinkRead { ask, owner, link });
                });
                return (None, false);
            }
            Command::CheckName { label: asked } => return self.check_name(asked).await,
            Command::GiveUpChoices { ask, label } => return self.give_up_choices_event(ask, label),
            // «×» on Overview's notice, kept until the result; no answer.
            Command::CloseNameNotice { identity, label } => {
                let _ = self
                    .name_requests
                    .update(&identity, &label, |r| r.close_notice());
                return (None, true);
            }
            Command::HideNameRequest { identity, label } => Event::Done {
                what: DoneWhat::Name,
                result: self.hide_name_request(&identity, &label),
                ask: None,
            },
            Command::OpenAppLink { text, ask } => match self.open_app_link(&text, ask) {
                // The decoded request comes from the background task.
                Ok(()) => return (None, false),
                Err(e) => Event::AppRequest {
                    request: Err(e),
                    ask,
                },
            },
            // NFT pictures as their documents store them (packed), or profile pictures: a
            // plain image file, never packed.
            Command::DrawArt { art, side, urgent } => return self.draw_art(art, side, urgent),
            // «Make a smaller copy», in the renderer's sandbox.
            Command::FitPicture { image, room } => match &self.artist {
                Some(artist) => {
                    artist.fit(image.into(), room);
                    return (None, false);
                }
                None => Event::PictureFitted {
                    result: Err(CoreError::NotAvailable(tr!("No picture").into())),
                },
            },
            Command::HideRequest { identity_id } => {
                match self.contact_job(ContactJob::Hide(identity_id)) {
                    Ok(()) => return (None, false),
                    Err(e) => Event::Done {
                        what: DoneWhat::Contact,
                        result: Err(e),
                        ask: None,
                    },
                }
            }
            Command::ReadMasternodeRewards {
                cancelled,
                ask,
                pro_tx,
                retry_failed_scan,
            } => {
                self.read_masternode_rewards(ask, pro_tx, retry_failed_scan, cancelled);
                return (None, false);
            }
            Command::ListRegistrationCollateral { ask, kind } => Event::RegistrationCollateral {
                ask,
                result: self.registration_collateral(kind).await,
            },
            Command::PrepareRegistration { ask, kind } => Event::RegistrationDraft {
                ask,
                result: self.registration_prepare(kind).await,
            },
            Command::PreviewRegistration { ask, terms } => Event::RegistrationPreview {
                ask,
                result: self.registration_preview(terms).await,
            },
            Command::CancelRegistrationPreview { ticket } => {
                self.registration_cancel_preview(ticket);
                return (None, false);
            }
            Command::TransferRegistrationCollateral { ask, password } => {
                Event::RegistrationTransfer {
                    ask,
                    result: self.registration_transfer(&password).await,
                }
            }
            Command::CheckRegistrationTransfer { ask, txid } => {
                let result = self.registration_transfer_check(&txid).await;
                Event::RegistrationTransferChecked { ask, txid, result }
            }
            Command::SubmitRegistration {
                ask,
                ticket,
                password,
            } => Event::RegistrationSubmitted {
                ask,
                result: self.registration_submit(ticket, &password).await,
            },
            Command::ResendRegistration { ask, id, password } => Event::RegistrationSubmitted {
                ask,
                result: self.registration_resend(&id, &password).await,
            },
            Command::CheckRegistrationStatus { ask, id } => {
                let result = self.registration_status(&id).await;
                Event::RegistrationStatus { ask, id, result }
            }
            Command::RevealRegistrationSecret { ask, password } => Event::RegistrationSecret {
                ask,
                result: self.registration_reveal(&password).await,
            },
            Command::ListCoins { ask } => Event::Coins {
                ask,
                result: self.list_coins().await,
            },
            Command::PreviewMixed { ask, to, amount } => Event::MixedPreview {
                ask,
                result: self.preview_mixed(&to, amount).await,
            },
            // The same coins whatever they go to; `to` is for the screens.
            Command::PreviewMixedLock { ask, amount, .. } => Event::MixedLockPreview {
                ask,
                result: self.preview_mixed_lock(amount).await,
            },
            Command::PreviewPayment { to } => match self.preview_payment(to.clone()) {
                Ok(()) => return (None, false),
                Err(e) => Event::PaymentPreview { to, result: Err(e) },
            },
            Command::ForgetApp { id } => match self.forget_app(&id) {
                Ok(()) => return (None, false),
                Err(e) => Event::Done {
                    what: DoneWhat::ForgetApp,
                    result: Err(e),
                    ask: None,
                },
            },
            Command::ReadAppBudgets { id } => match self.read_app_budgets(&id) {
                Ok(()) => return (None, false),
                Err(e) => Event::Done {
                    what: DoneWhat::AppBudgets,
                    result: Err(e),
                    ask: None,
                },
            },
            // Every spend passes the one gate first: refused, it is answered as the
            // operation's own failure, and nothing of it was checked, locked or signed.
            Command::Spend {
                op,
                password,
                ask,
                large_confirmed,
            } => {
                // The answer carries the window's number back, whether it comes
                // now or from a job started for it ([`Self::answer_later`]).
                self.spend_ask = Some(ask);
                let (event, changed) = self.handle_spend(op, password, large_confirmed).await;
                self.spend_ask = None;
                return (event.map(|e| e.answering(ask)), changed);
            }
            Command::SetLargeSpend { duffs, password } => Event::Done {
                what: DoneWhat::LargeSpend,
                result: self.set_large_spend(duffs, password.as_ref()).await,
                ask: None,
            },
            Command::SetPasswordEachSend { on, password } => Event::Done {
                what: DoneWhat::PasswordEachSend,
                result: self.set_password_each_send(on, password.as_ref()).await,
                ask: None,
            },
            // Turning a request down spends nothing: no password.
            Command::DeclineApp { id } => match self.answer_app(id, false, None) {
                Ok(_) => Event::Done {
                    what: DoneWhat::App,
                    result: Ok(()),
                    ask: None,
                },
                Err(e) => Event::Done {
                    what: DoneWhat::App,
                    result: Err(e),
                    ask: None,
                },
            },
            Command::SaveAddress { address, label } => return self.save_address(address, label),
            Command::ForgetAddress { address } => {
                let result = self
                    .address_book
                    .forget(address.trim())
                    .map_err(CoreError::NotAvailable);
                self.dirty.store(true, Ordering::Relaxed);
                Event::Done {
                    what: DoneWhat::AddressBook,
                    result,
                    ask: None,
                }
            }
            // Asked with the next snapshot (`shown_nfts`), as a due refresh is.
            Command::RefreshNfts => {
                self.nfts.ask_now();
                // A failed search of one's own collections goes again too.
                self.own_contracts_again_all();
                return (None, true);
            }
            Command::AddCollection { id } => Event::Done {
                what: DoneWhat::Collection,
                result: self.add_collection(&id).await,
                ask: None,
            },
            Command::RemoveCollection { id } => Event::Done {
                what: DoneWhat::Collection,
                result: self.remove_collection(&id),
                ask: None,
            },
            Command::TrustIssuer { issuer } => Event::Done {
                what: DoneWhat::Collection,
                result: self.trust_issuer(&issuer),
                ask: None,
            },
            Command::ForgetIssuer { issuer } => Event::Done {
                what: DoneWhat::Collection,
                result: self.forget_issuer(&issuer),
                ask: None,
            },
            Command::RefreshContacts => {
                if self.chain.platform_ready() {
                    self.build_contact_accounts();
                    self.sync_private_contacts();
                }
                return (None, false);
            }
            // Every identity's credits at the next round.
            Command::ReadAllCredits => {
                // Woken only when that round reads them all — once a minute.
                if self.credits_all_asked.ask() {
                    self.balances_stale.notify_one();
                }
                return (None, false);
            }
            Command::ReadIdentityKeys { identity } => match self.read_identity_keys(identity) {
                Ok(()) => return (None, false),
                Err(e) => Event::Done {
                    what: DoneWhat::KeysRead,
                    result: Err(e),
                    ask: None,
                },
            },
            Command::FindIdentities => {
                self.discover_identities();
                return (None, true);
            }
            // Counted as the unlock is, and only from an open wallet: a
            // locked one would be opened by its password here without the unlock's count.
            Command::AskPhraseCheck { password } => match match self.unlocked {
                None => Err(locked()),
                Some(_) => self.open_vault_counted(&password).await,
            } {
                Ok((_, secret)) => {
                    let words: Vec<&str> = secret.phrase.split_whitespace().collect();
                    let (questions, answers) = crate::phrase_check::questions(&words, &mut os_dice);
                    // The passphrase is asked only of a wallet that has one.
                    let saved = Some(secret.passphrase.clone()).filter(|p| !p.is_empty());
                    let quiz = PhraseQuiz {
                        questions: questions.clone(),
                        passphrase: saved.is_some(),
                    };
                    self.phrase_check = Some((questions, answers, saved));
                    Event::PhraseCheck(Ok(quiz))
                }
                Err(e) => Event::PhraseCheck(Err(e)),
            },
            Command::CheckPhraseWords { picks, passphrase } => match self.phrase_check.take() {
                Some((questions, answers, saved)) => Event::PhraseChecked {
                    wrong: crate::phrase_check::first_wrong(&questions, &answers, &picks),
                    // Compared as BIP-39 salts it (NFKD); none asked of a wallet without one.
                    passphrase_wrong: saved.is_some_and(|saved| {
                        passphrase.is_none_or(|typed| {
                            *passphrase::normalized(typed.expose())
                                != *passphrase::normalized(&saved)
                        })
                    }),
                },
                // Answered already, or the wallet locked meanwhile: ask again.
                None => Event::PhraseCheck(Err(CoreError::NotAvailable(
                    tr!("The check has ended: start it again").into(),
                ))),
            },
            Command::ChooseIdentity { id } => return self.choose_identity(id).await,
            Command::CheckContract { identity, draft } => {
                match self.check_contract(identity.clone(), draft.clone()) {
                    Ok(()) => return (None, false),
                    Err(e) => Event::ContractChecked {
                        identity,
                        draft,
                        result: Err(e),
                    },
                }
            }
            Command::PlanSeries { target, kind } => {
                match self.plan_series(target.clone(), kind.clone()) {
                    Ok(()) => return (None, false),
                    Err(e) => Event::SeriesPlanned {
                        target,
                        kind,
                        result: Err(e),
                    },
                }
            }
            Command::PlanModel {
                identity,
                model,
                mint,
                ..
            } => match self.plan_model(identity, model, mint) {
                Ok(()) => return (None, false),
                Err(e) => Event::ModelPlanned { result: Err(e) },
            },
            Command::StopSeries { id } => {
                self.stop_series(id);
                return (None, true);
            }
            Command::CloseSeries { id } => {
                let _ = self.close_series(id);
                return (None, true);
            }
            Command::DeleteWallet { password, wallet } => {
                match wallet.filter(|id| *id != self.wallet) {
                    // Another wallet: not "delete", which the app takes for the open one gone.
                    Some(id) => Event::Done {
                        what: DoneWhat::DeleteOther,
                        result: self.delete_other(&id, password.as_ref()).await,
                        ask: None,
                    },
                    None => Event::Done {
                        what: DoneWhat::Delete,
                        result: self.delete_wallet(password.as_ref()).await,
                        ask: None,
                    },
                }
            }
            Command::Resync => Event::Done {
                what: DoneWhat::Resync,
                result: self.ask_resync().await,
                ask: None,
            },
            Command::SwitchWallet { id, password } => {
                return self.switch_wallet(id, password).await;
            }
            Command::AddWallet => {
                // The first wallet's onboarding is no adding: there is nothing to go back to.
                if self.adding_from.is_some() || self.saved.is_none() {
                    return (None, false);
                }
                // An empty folder for the onboarding; it is a wallet once its vault is written.
                // The current one stays the one opened next until then.
                self.switch_to = Some(wallets::new_id(&self.paths.root));
                self.adding_from = Some(self.wallet.clone());
                self.adding_open = self.unlocked.is_some();
                return (None, true);
            }
            Command::CancelAddWallet => match self.adding_from.clone() {
                Some(from) if self.saved.is_none() => {
                    self.switch_to = Some(from);
                    return (None, true);
                }
                _ => return (None, false),
            },
            Command::Rebroadcast { txid } => {
                let result = self.rebroadcast(txid).await;
                let changed = result.is_ok();
                return (
                    Some(Event::Done {
                        what: DoneWhat::Rebroadcast,
                        result,
                        ask: None,
                    }),
                    changed,
                );
            }
            Command::SetNote { key, text } => {
                let result = self.set_note(key, &text.0).await;
                let changed = result.is_ok();
                return (
                    Some(Event::Done {
                        what: DoneWhat::Note,
                        result,
                        ask: None,
                    }),
                    changed,
                );
            }
            Command::SetTaxTransfer {
                key,
                transfer,
                default_transfer,
            } => {
                let result = self.set_tax_transfer(key, transfer, default_transfer).await;
                let changed = result.is_ok();
                return (
                    Some(Event::Done {
                        what: DoneWhat::TaxCategory,
                        result,
                        ask: None,
                    }),
                    changed,
                );
            }
            Command::TryFileAgain { file } => {
                let result = self.local_file(file, true);
                return (
                    Some(Event::Done {
                        what: DoneWhat::LocalFile,
                        result,
                        ask: None,
                    }),
                    true,
                );
            }
            Command::StartFileOver { file } => {
                let result = self.local_file(file, false);
                return (
                    Some(Event::Done {
                        what: DoneWhat::LocalFile,
                        result,
                        ask: None,
                    }),
                    true,
                );
            }
            // Nothing in the snapshot changes on a save; a restore changes the notes,
            // the address book and the contacts' rows.
            Command::SaveBackup { path, settings } => {
                let result = self.save_backup(path, settings).await;
                return (Some(Event::BackupSaved(result)), false);
            }
            Command::SetAutoBackup { folder, settings } => {
                let result = self.set_auto_backup(folder, settings);
                let changed = result.is_ok();
                return (
                    Some(Event::Done {
                        what: DoneWhat::AutoBackup,
                        result,
                        ask: None,
                    }),
                    changed,
                );
            }
            Command::RestoreBackup { path } => {
                let result = self.restore_backup(path).await;
                return (Some(Event::BackupRestored(result)), true);
            }
            Command::RenameWallet { id, name, color } => {
                return self.rename_wallet(id, name, color);
            }
            Command::FindToken { id } => return self.find_token(id),
            Command::ReadWorkshop { ask } => return self.read_workshop(ask),
            Command::SearchTokens { keyword } => return self.search_tokens(keyword),
            Command::TrackToken { token_id, on } => return self.track_token(token_id, on),
            Command::FindMyTokens => return self.find_my_tokens(true),
            Command::ReadTokenHistory { token, earlier } => {
                self.read_token_history(token, earlier);
                return (None, false);
            }
            // The facts, prices among them, are read with the next snapshot.
            Command::ReadTokenPage { token_id, check } => {
                self.read_token_page(token_id, check);
                return (None, false);
            }
            Command::ReadTokenPrices => {
                ops::tokens::make_due(&self.tokens.facts_handle(), &self.tokens.reading_handle());
                return (None, true);
            }
            // Every command above is handled without reaching these arms; they stay named so
            // the match is exhaustive and a new command cannot fall through at runtime.
            Command::ReviewSharedExit { .. }
            | Command::PrepareSharedExit { .. }
            | Command::ReviewSharedReward { .. }
            | Command::OpenSharedProposal { .. }
            | Command::SignSharedConsent { .. }
            | Command::SignSharedFunding { .. }
            | Command::PrepareSharedStandby { .. }
            | Command::PrepareSharedReward { .. }
            | Command::DeclineSharedCoins { .. } => {
                unreachable!("shared commands are answered before this match")
            }
        };
        (Some(event), true)
    }
}

/// What a fee rate out of bounds is refused with.
fn fee_rate_refusal() -> CoreError {
    CoreError::NotAvailable(tr!("The fee must be from 1,000 to 1,000,000 duffs per kB").into())
}

#[cfg(test)]
mod offline_tests;

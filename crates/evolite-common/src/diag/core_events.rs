//! What the journal keeps of the traffic between the UI and the core: the name of each command,
//! what each answer was and how it ended, and changes of the sync and of the vault. Never a
//! command's contents (amounts, addresses, names, passwords), never an answer's.

use super::Record;
use evolite_api::{
    Command, CoreError, Event, SharedError, SharedRegistrationProblem, SharedSharesProblem, Spend,
    SyncStage, VaultState,
};

/// A command by name only.
pub fn command(command: &Command) -> Record {
    Record::Command {
        name: command_name(command),
    }
}

/// The name of a command, from this closed list; never its contents.
pub fn command_name(command: &Command) -> &'static str {
    match command {
        Command::NewPhrase { .. } => "new_phrase",
        Command::UsePhrase { .. } => "use_phrase",
        Command::CreateWallet { .. } => "create_wallet",
        Command::Unlock { .. } => "unlock",
        Command::Lock => "lock",
        Command::AutoLock { .. } => "auto_lock",
        Command::Touch => "touch",
        Command::ChangePassword { .. } => "change_password",
        Command::ResolveName { .. } => "resolve_name",
        Command::SuggestNames { .. } => "suggest_names",
        Command::StrangerPictures { .. } => "stranger_pictures",
        Command::Spend { op, .. } => spend(op),
        Command::SetPasswordEachSend { .. } => "set_password_each_send",
        Command::SetLargeSpend { .. } => "set_large_spend",
        Command::ReadAppBudgets { .. } => "read_app_budgets",
        Command::ForgetApp { .. } => "forget_app",
        Command::ReadProposals { .. } => "read_proposals",
        Command::ReadProposalVotes { .. } => "read_proposal_votes",
        Command::Vote { .. } => "vote",
        Command::BudgetRead { .. } => "budget_read",
        Command::BudgetRefresh { .. } => "budget_refresh",
        Command::BudgetVotePreview { .. } => "budget_vote_preview",
        Command::BudgetVote { .. } => "budget_vote",
        Command::BudgetStop { .. } => "budget_stop",
        Command::BudgetProposalPreview { .. } => "budget_proposal_preview",
        Command::BudgetProposalRetry { .. } => "budget_proposal_retry",
        Command::BudgetProposalDiscardDraft { .. } => "budget_proposal_discard",
        Command::BudgetProposalSetSubmitConfig { .. } => "budget_proposal_config",
        Command::BudgetProposalCheckRpc { .. } => "budget_proposal_check_rpc",
        Command::ReadVotingContests { .. } => "read_voting_contests",
        Command::ReadMasternodeUpdate { .. } => "read_masternode_update",
        Command::ReadNodeVotes { .. } => "read_node_votes",
        Command::AddVotingKey { .. } => "add_voting_key",
        Command::RemoveVotingKey { .. } => "remove_voting_key",
        Command::ReadContenderLink { .. } => "read_contender_link",
        Command::CheckName { .. } => "check_name",
        Command::GiveUpChoices { .. } => "give_up_choices",
        Command::HideNameRequest { .. } => "hide_name_request",
        Command::CloseNameNotice { .. } => "close_name_notice",
        Command::OpenAppLink { .. } => "open_app_link",
        Command::DeclineApp { .. } => "decline_app",
        Command::DrawArt { .. } => "draw_art",
        Command::RevealPhrase { .. } => "reveal_phrase",
        // No address, no text.
        Command::ReviewSharedExit { .. } => "review_shared_exit",
        Command::PrepareSharedExit { .. } => "prepare_shared_exit",
        Command::OpenSharedProposal { .. } => "open_shared_proposal",
        Command::SignSharedConsent { .. } => "sign_shared_consent",
        Command::SignSharedFunding { .. } => "sign_shared_funding",
        Command::PrepareSharedStandby { .. } => "prepare_shared_standby",
        Command::ReviewSharedReward { .. } => "review_shared_reward",
        Command::PrepareSharedReward { .. } => "prepare_shared_reward",
        Command::DeclineSharedCoins { .. } => "decline_shared_coins",
        Command::SignMessage { .. } => "sign_message",
        Command::ExportXpub { .. } => "export_xpub",
        Command::RevealIdentityKey { .. } => "reveal_identity_key",
        Command::HideRequest { .. } => "hide_request",
        Command::PreviewPayment { .. } => "preview_payment",
        Command::ListRegistrationCollateral { .. } => "list_registration_collateral",
        Command::PrepareRegistration { .. } => "prepare_registration",
        Command::PreviewRegistration { .. } => "preview_registration",
        Command::CancelRegistrationPreview { .. } => "cancel_registration_preview",
        Command::TransferRegistrationCollateral { .. } => "transfer_registration_collateral",
        Command::CheckRegistrationTransfer { .. } => "check_registration_transfer",
        Command::SubmitRegistration { .. } => "submit_registration",
        Command::ResendRegistration { .. } => "resend_registration",
        Command::CheckRegistrationStatus { .. } => "check_registration_status",
        Command::RevealRegistrationSecret { .. } => "reveal_registration_secret",
        Command::ListCoins { .. } => "list_coins",
        Command::ReadMasternodeRewards { .. } => "read_masternode_rewards",
        // Amount and address stay out.
        Command::PreviewMixed { .. } => "preview_mixed",
        Command::PreviewMixedLock { .. } => "preview_mixed_lock",
        Command::FindIdentities => "find_identities",
        Command::RefreshNfts => "refresh_nfts",
        // No id in the journal.
        Command::AddCollection { .. } => "add_collection",
        Command::RemoveCollection { .. } => "remove_collection",
        Command::TrustIssuer { .. } => "trust_issuer",
        Command::ForgetIssuer { .. } => "forget_issuer",
        Command::ReadIdentityKeys { .. } => "read_identity_keys",
        Command::ReadAllCredits => "read_all_credits",
        Command::RefreshContacts => "refresh_contacts",
        Command::ChooseIdentity { .. } => "choose_identity",
        Command::CheckContract { .. } => "check_contract",
        Command::PlanSeries { .. } => "plan_series",
        Command::PlanModel { .. } => "plan_model",
        Command::FitPicture { .. } => "fit_picture",
        Command::StopSeries { .. } => "stop_series",
        Command::CloseSeries { .. } => "close_series",
        Command::DeleteWallet { .. } => "delete_wallet",
        Command::AskPhraseCheck { .. } => "ask_phrase_check",
        Command::CheckPhraseWords { .. } => "check_phrase_words",
        Command::Resync => "resync",
        Command::SaveAddress { .. } => "save_address",
        Command::ForgetAddress { .. } => "forget_address",
        Command::CoreNode { .. } => "core_node",
        Command::FiatRate { .. } => "fiat_rate",
        Command::CheckUpdate { .. } => "check_update",
        Command::AdvancedFeatures { .. } => "advanced_features",
        Command::ReceiveAddress { .. } => "receive_address",
        // Which wallet, and its name, stay off the journal.
        Command::SwitchWallet { .. } => "switch_wallet",
        Command::AddWallet => "add_wallet",
        Command::CancelAddWallet => "cancel_add_wallet",
        Command::SetNote { .. } => "set_note",
        // Which payment stays off the journal.
        Command::Rebroadcast { .. } => "rebroadcast",
        // Which operation, and its category, stay off the journal.
        Command::SetTaxTransfer { .. } => "set_tax_transfer",
        // Which file only, never where it is.
        Command::TryFileAgain { .. } => "try_file_again",
        Command::StartFileOver { .. } => "start_file_over",
        // Never the path, nor the settings it carries.
        Command::SaveBackup { .. } => "save_backup",
        Command::RestoreBackup { .. } => "restore_backup",
        // Never the folder.
        Command::SetAutoBackup { .. } => "set_auto_backup",
        Command::RenameWallet { .. } => "rename_wallet",
        // Which token, and the word looked for, stay off the journal.
        Command::FindToken { .. } => "find_token",
        // Which collection or model stays off the journal.
        Command::ReadWorkshop { .. } => "read_workshop",
        Command::SearchTokens { .. } => "search_tokens",
        Command::TrackToken { .. } => "track_token",
        Command::FindMyTokens => "find_my_tokens",
        Command::ReadTokenHistory { .. } => "read_token_history",
        Command::ReadTokenPrices => "read_token_prices",
        Command::ReadTokenPage { .. } => "read_token_page",
    }
}

/// A spend by the name its command had before the password gate, so old and new
/// journals read alike.
fn spend(op: &Spend) -> &'static str {
    match op {
        Spend::Send { .. } => "send",
        Spend::SendMany { .. } => "send_many",
        Spend::WithdrawRewards { .. } => "withdraw_rewards",
        Spend::CreateBudgetProposal { .. } => "budget_proposal",
        Spend::SendMixed { .. } => "send_mixed",
        Spend::TopUpIdentity { .. } => "top_up_identity",
        Spend::ResumeTopUp => "resume_top_up",
        Spend::FundAddress { .. } => "fund_address",
        Spend::ResumeFundAddress { .. } => "resume_fund_address",
        Spend::CreateIdentity { .. } => "create_identity",
        Spend::CreateIdentityFromPool { .. } => "create_identity_from_pool",
        Spend::ShieldRefund => "shield_refund",
        Spend::CreateIdentityFromMixed { .. } => "create_identity_from_mixed",
        Spend::TopUpFromMixed { .. } => "top_up_from_mixed",
        Spend::ShieldFromMixed { .. } => "shield_from_mixed",
        Spend::ResumeIdentity => "resume_identity",
        Spend::AddName { .. } => "add_name",
        Spend::CreateProposal { .. } => "create_proposal",
        Spend::ProposalVote { .. } => "proposal_vote",
        Spend::SetNameLink { .. } => "set_name_link",
        Spend::GiveUpName { close: false, .. } => "give_up_name_free",
        Spend::GiveUpName { close: true, .. } => "give_up_name_close",
        Spend::Shield { .. } => "shield",
        Spend::Unshield { .. } => "unshield",
        Spend::UnshieldToCore { .. } => "unshield_to_core",
        Spend::TopUpFromPool { .. } => "top_up_from_pool",
        Spend::AddContact { .. } => "add_contact",
        Spend::AcceptContact { .. } => "accept_contact",
        Spend::SaveProfile { .. } => "save_profile",
        Spend::ApproveApp { .. } => "approve_app",
        Spend::GiftNft { .. } => "gift_nft",
        Spend::RegisterContract { .. } => "register_contract",
        Spend::NftBatch { .. } => "nft_batch",
        Spend::CreateModel { .. } => "create_model",
        Spend::ContinueSeries { .. } => "continue_series",
        Spend::SendToken { .. } => "send_token",
        Spend::ClaimToken { .. } => "claim_token",
        Spend::BuyToken { .. } => "buy_token",
        Spend::IssuerAction { .. } => "issuer_action",
        Spend::DisconnectApp { .. } => "disconnect_app",
        Spend::UpdateKeys { .. } => "update_keys",
        Spend::ResendRequests { .. } => "resend_requests",
    }
}

/// The kind of an error, without its text.
pub fn error_kind(error: &CoreError) -> &'static str {
    match error {
        CoreError::PrivateContact(evolite_api::PrivateContactError::Pending) => {
            "payment_on_its_way"
        }
        CoreError::PrivateContact(_) => "private_contact",
        CoreError::NotAvailable(_) => "not_available",
        CoreError::WrongPassword => "wrong_password",
        CoreError::BadPhrase => "bad_phrase",
        CoreError::NameNotFound => "name_not_found",
        CoreError::NetworkNotReady { .. } => "network_not_ready",
        CoreError::BadName => "bad_name",
        CoreError::BadAmount => "bad_amount",
        CoreError::BadAddress => "bad_address",
        CoreError::NotEnough => "not_enough",
        CoreError::TokenPriceGrew => "token_price_grew",
        CoreError::KeysChanged => "keys_changed",
        CoreError::NotSynced => "not_synced",
        CoreError::CollateralResolving => "collateral_resolving",
        CoreError::Failed(_) => "failed",
        CoreError::Shared(error) => shared_error_kind(error),
        CoreError::Budget(_) => "budget_error",
        CoreError::BudgetProposal(_) => "budget_proposal_error",
        CoreError::Unclear | CoreError::UnclearWhich => "unclear",
        CoreError::PaymentOnItsWay => "payment_on_its_way",
        CoreError::BadLink => "bad_link",
        CoreError::TooManyTries { .. } => "too_many_tries",
        CoreError::LargeSpendNotConfirmed => "large_spend_not_confirmed",
        CoreError::PicturesOff(_) => "pictures_off",
        // Which read failed, no id.
        CoreError::AppLink(evolite_api::AppLinkRefusal::ReadFailed { stage, .. }) => match stage {
            evolite_api::ConnectRead::Group => "app_link_read_group",
            evolite_api::ConnectRead::Contract => "app_link_read_contract",
            evolite_api::ConnectRead::EncKeys => "app_link_read_enc_keys",
        },
        CoreError::AppLink(_) => "app_link",
        // The excess itself stays out.
        CoreError::MixedExcess { .. } => "mixed_excess",
        CoreError::ContestFundChanged { .. } => "contest_fund_changed",
        CoreError::CollateralChosen => "collateral_chosen",
        CoreError::NameUnavailable(_) => "name_unavailable",
    }
}

fn shared_error_kind(error: &SharedError) -> &'static str {
    use SharedError as E;
    match error {
        E::FileUnreadable => "shared_file_unreadable",
        E::FileTooLarge => "shared_file_too_large",
        E::NotUtf8 => "shared_file_not_utf8",
        E::InvalidJson => "shared_file_invalid_json",
        E::NotSession => "shared_not_session",
        E::UnsupportedVersion => "shared_unsupported_version",
        E::WrongNetwork => "shared_wrong_network",
        E::MalformedField(_) => "shared_malformed_field",
        E::Labels => "shared_labels",
        E::BadSignature { .. } => "shared_bad_signature",
        E::SessionMissing => "shared_session_missing",
        E::InvalidRegistrationId => "shared_invalid_registration_id",
        E::InvalidHeight => "shared_invalid_height",
        E::OtherSession => "shared_other_session",
        E::OlderRevision => "shared_older_revision",
        E::Conflict => "shared_conflict",
        E::RowChanged => "shared_row_changed",
        E::ContributionChanged => "shared_contribution_changed",
        E::NotEditable => "shared_not_editable",
        E::NotFrozen => "shared_not_frozen",
        E::MissingFundingInput => "shared_missing_funding_input",
        E::InvalidProtX => "shared_invalid_protx",
        E::ConsentHash => "shared_consent_hash",
        E::FundingMismatch => "shared_funding_mismatch",
        E::InvalidSessionTransaction => "shared_invalid_session_transaction",
        E::Edited => "shared_edited",
        E::ProposalChanged => "shared_proposal_changed",
        E::ProposalNotAwaitingConsent => "shared_proposal_not_awaiting_consent",
        E::ProposalNotCombined => "shared_proposal_not_combined",
        E::ProposalFeeChanged => "shared_proposal_fee_changed",
        E::RegistrationInvalid(problem) => shared_registration_problem_kind(problem),
        E::NotSharedRegistration => "shared_not_shared_registration",
        E::WalletNotReady => "shared_wallet_not_ready",
        E::NoOwnShare => "shared_no_own_share",
        E::NoOwnContribution => "shared_no_own_contribution",
        E::NoContributionInputs => "shared_no_contribution_inputs",
        E::UnknownShare => "shared_unknown_share",
        E::OwnerKeyUnavailable => "shared_owner_key_unavailable",
        E::NotShareOwner => "shared_not_share_owner",
        E::MalformedAddress(_) => "shared_malformed_address",
        E::AddressNotInWallet => "shared_address_not_in_wallet",
        E::MalformedContributionInput => "shared_malformed_contribution_input",
        E::CoinUnavailable => "shared_coin_unavailable",
        E::DuplicateCoin => "shared_duplicate_coin",
        E::AmountOutOfRange => "shared_amount_out_of_range",
        E::InvalidAmount(_) => "shared_invalid_amount",
        E::InsufficientCoins => "shared_insufficient_coins",
        E::FeeAbove { .. } => "shared_fee_above",
        E::ShareNotAsAgreed => "shared_share_not_as_agreed",
        E::UnexpectedOutput { .. } => "shared_unexpected_output",
        E::MissingOutput => "shared_missing_output",
        E::ConsentIncomplete => "shared_consent_incomplete",
        E::InvalidConsent => "shared_invalid_consent",
        E::OfferTimeLocked => "shared_offer_time_locked",
        E::NoCoinsChosen => "shared_no_coins_chosen",
        E::CoinNotOurs => "shared_coin_not_ours",
        E::CoinNoKeyPath => "shared_coin_no_key_path",
        E::CoinNotSpent => "shared_coin_not_spent",
        E::CoinSpentTwice => "shared_coin_spent_twice",
        E::CoinAlreadySigned => "shared_coin_already_signed",
        E::CoinNotChosen => "shared_coin_not_chosen",
        E::SigningFailed => "shared_signing_failed",
        E::RewardAddressInvalid => "shared_reward_address_invalid",
        E::RewardAddressNotP2pkhP2sh => "shared_reward_address_type",
        E::RewardAddressUnchanged => "shared_reward_address_unchanged",
        E::RewardAddressReused => "shared_reward_address_reused",
        E::RewardReviewStale => "shared_reward_review_stale",
        E::NoSpendableCoins => "shared_no_spendable_coins",
        E::RewardUpdateInvalid => "shared_reward_update_invalid",
        E::InvalidDissolutionFee => "shared_invalid_dissolution_fee",
        E::ShareDoesNotCoverPenaltyAndFee => "shared_share_short",
        E::MissingCollateral => "shared_missing_collateral",
        E::CollateralMismatch => "shared_collateral_mismatch",
        E::InvalidEarlyPeriod => "shared_invalid_early_period",
        E::InvalidDissolution => "shared_invalid_dissolution",
        E::DissolutionTermsChanged => "shared_dissolution_terms_changed",
        E::CoinReservedElsewhere => "shared_coin_reserved_elsewhere",
        E::ReservationUnavailable => "shared_reservation_unavailable",
        E::NoReservedCoins => "shared_no_reserved_coins",
        E::CoinsNotReserved => "shared_coins_not_reserved",
        E::ReservedCoinUnavailable => "shared_reserved_coin_unavailable",
        E::InvalidCoinOutpoint => "shared_invalid_coin_outpoint",
        E::DeclineFailed => "shared_decline_failed",
        E::NotTestnet => "shared_not_testnet",
        E::V24Inactive => "shared_v24_inactive",
        E::HeadersNotSynced => "shared_headers_not_synced",
        E::MasternodeListNotSynced => "shared_masternode_list_not_synced",
        E::MasternodeListUnavailable => "shared_masternode_list_unavailable",
        E::RegistrationNotInActiveList => "shared_registration_not_active",
        E::RegistrationUnavailable => "shared_registration_unavailable",
        E::RegistrationNotConfirmed => "shared_registration_not_confirmed",
        E::RegistrationConflicting => "shared_registration_conflicting",
        E::BuildFailed => "shared_build_failed",
        E::Internal => "shared_internal",
    }
}

fn shared_registration_problem_kind(problem: &SharedRegistrationProblem) -> &'static str {
    use SharedRegistrationProblem as P;
    match problem {
        P::Version => "shared_registration_version",
        P::NotRegular => "shared_registration_not_regular",
        P::Mode => "shared_registration_mode",
        P::NotShared => "shared_registration_not_shared",
        P::ExternalCollateral => "shared_registration_external_collateral",
        P::OwnerKey => "shared_registration_owner_key",
        P::Payouts => "shared_registration_payouts",
        P::KeyNull => "shared_registration_key_null",
        P::Shares(problem) => match problem {
            SharedSharesProblem::Count => "shared_shares_count",
            SharedSharesProblem::Amount => "shared_shares_amount",
            SharedSharesProblem::AmountSum => "shared_shares_amount_sum",
            SharedSharesProblem::EarlyPeriod => "shared_shares_early_period",
            SharedSharesProblem::KeyNull => "shared_shares_key_null",
            SharedSharesProblem::DupKey => "shared_shares_dup_key",
            SharedSharesProblem::DupRefund => "shared_shares_dup_refund",
            SharedSharesProblem::Payee => "shared_shares_payee",
            SharedSharesProblem::PayeeReuse => "shared_shares_payee_reuse",
            SharedSharesProblem::Penalty => "shared_shares_penalty",
        },
    }
}

fn outcome<T>(result: &Result<T, CoreError>) -> &'static str {
    result.as_ref().map_or_else(error_kind, |_| "ok")
}

/// A backup's end as a code.
fn backup_outcome<T>(result: &Result<T, evolite_api::backup::BackupError>) -> &'static str {
    use evolite_api::backup::BackupError as E;
    match result {
        Ok(_) => "ok",
        Err(E::Locked) => "locked",
        Err(E::TrainingUnavailable) => "training_unavailable",
        Err(E::OtherWallet) => "other_wallet",
        Err(E::OtherNetwork(_)) => "other_network",
        Err(E::Newer) => "newer",
        Err(E::Damaged) => "damaged",
        Err(E::Io(_)) => "io",
        Err(E::Partial { .. }) => "partial",
    }
}

/// Why the renderer did not draw a picture, from its fixed reasons (`art.rs`): words those
/// English texts contain, matched in the core's own text (never shown, so not `tr!`).
fn art_reason(error: &CoreError) -> &'static str {
    let CoreError::Failed(text) = error else {
        return error_kind(error);
    };
    [
        ("too large", "limit"),
        ("not supported", "unsupported"),
        ("damaged", "invalid"),
        ("too long", "timeout"),
        ("stopped", "crashed"),
    ]
    .iter()
    .find(|(words, _)| text.contains(words))
    .map_or("other", |(_, reason)| reason)
}

/// What an answer was and how it ended; snapshots, progress and drawn pictures are not
/// answers (snapshots go through [`Watch`]).
#[allow(clippy::too_many_lines, reason = "one mapping of core answers")]
pub fn answer(event: &Event) -> Option<Record> {
    let (what, outcome) = match event {
        // A funding's amount is in its own line (`Record::AddressFund`), not here.
        // A registration's numbers are in its own line (`Record::ContractRegistered`).
        Event::Snapshot(_)
        | Event::Progress { .. }
        | Event::AddressFunded { .. }
        | Event::ContractRegistered { .. } => return None,
        Event::Art { result, .. } => {
            return result.as_ref().err().map(|e| Record::Art {
                reason: art_reason(e),
            });
        }
        Event::NewPhrase(_) => ("new_phrase", "ok"),
        Event::BudgetVotePreviewed { result, .. } => ("budget_vote_preview", outcome(result)),
        Event::BudgetVoteResult { result, .. } => ("budget_vote", outcome(result)),
        Event::BudgetProposalPreviewed { result, .. } => {
            ("budget_proposal_preview", outcome(result))
        }
        Event::BudgetProposalRetried { result, .. } => ("budget_proposal_retry", outcome(result)),
        Event::BudgetProposalConfigSaved { result, .. } => {
            ("budget_proposal_config", outcome(result))
        }
        Event::BudgetProposalRpcChecked { result, .. } => {
            ("budget_proposal_check_rpc", outcome(result))
        }
        Event::PhraseAccepted(r) => ("phrase_accepted", outcome(r)),
        Event::NameResolved { result, .. } => ("name_resolved", outcome(result)),
        Event::ContractChecked { result, .. } => ("contract_checked", outcome(result)),
        Event::SeriesPlanned { result, .. } => ("series_planned", outcome(result)),
        Event::ModelPlanned { result } => ("model_planned", outcome(result)),
        Event::PictureFitted { result } => ("picture_fitted", outcome(result)),
        Event::Done { what, result, .. } => (what.as_str(), outcome(result)),
        Event::PhraseRevealed(r) => ("phrase_revealed", outcome(r)),
        // «message signed», never the signature.
        Event::SharedExitReviewed(_, r) => ("shared_exit_reviewed", outcome(r)),
        Event::SharedExitPrepared(_, r) => ("shared_exit_prepared", outcome(r)),
        Event::SharedProposalOpened(_, r) => ("shared_proposal_opened", outcome(r)),
        Event::SharedProposalConsentSigned(_, r) => ("shared_proposal_consent_signed", outcome(r)),
        Event::SharedProposalFundingSigned(_, r) => ("shared_proposal_funding_signed", outcome(r)),
        Event::SharedStandbyPrepared(_, r) => ("shared_standby_prepared", outcome(r)),
        Event::SharedRewardReviewed(_, r) => ("shared_reward_reviewed", outcome(r)),
        Event::SharedRewardPrepared(_, r) => ("shared_reward_prepared", outcome(r)),
        Event::SharedCoinsDeclined(_, r) => ("shared_coins_declined", outcome(r)),
        Event::MessageSigned(r) => ("message_signed", outcome(r)),
        // «xpub shown», never the key.
        Event::Xpub(r) => ("xpub", outcome(r)),
        // How it ended only — no file, no folder, no counts.
        Event::BackupSaved(r) => ("backup_saved", backup_outcome(r)),
        Event::BackupRestored(r) => ("backup_restored", backup_outcome(r)),
        Event::IdentityKeyRevealed(r) => ("identity_key_revealed", outcome(r)),
        Event::Sent { result: r, .. } => ("sent", outcome(r)),
        Event::VoteOutcome { outcome, .. } => (
            "vote_outcome",
            match outcome {
                evolite_api::voting::Outcome::Counted => "counted",
                evolite_api::voting::Outcome::Unclear => "unclear",
                evolite_api::voting::Outcome::NotSent(_) => "not_sent",
                evolite_api::voting::Outcome::Rejected { .. } => "rejected",
            },
        ),
        Event::VotingContestsRead { partial, .. } => {
            ("voting_contests", if *partial { "partial" } else { "read" })
        }
        Event::MasternodeUpdateRead { result, .. } => (
            "masternode_update",
            if result.is_some() {
                "read"
            } else {
                "unavailable"
            },
        ),
        Event::Proposals { result, .. } => ("proposals", outcome(result)),
        Event::ProposalVotes { result, .. } => ("proposal_votes", outcome(result)),
        Event::ProposalOutcome { .. } => return None,
        Event::NodeVotesRead { votes, .. } => {
            ("node_votes", if votes.read { "read" } else { "unread" })
        }
        Event::VotingKeyChanged(result) => (
            "voting_key_changed",
            if result.is_ok() { "ok" } else { "refused" },
        ),
        Event::ContenderLinkRead { link, .. } => (
            "contender_link_read",
            match link {
                evolite_api::ContenderLink::Some(_) => "present",
                evolite_api::ContenderLink::None | evolite_api::ContenderLink::NoContract => {
                    "absent"
                }
                _ => "unread",
            },
        ),
        // Only the outcome, nothing of the payment.
        Event::Settled { outcome: o, .. } => (
            "settled",
            match o {
                evolite_api::Settled::Done => "done",
                evolite_api::Settled::NotDone => "not_done",
                evolite_api::Settled::NotKnown => "not_known",
            },
        ),
        Event::NameChecked { result, .. } => ("name_checked", outcome(result)),
        Event::GiveUpChoices { result, .. } => ("give_up_choices", outcome(result)),
        // How it ended only: no label, no identity.
        Event::NameContestEnded { result, .. } => (
            "name_contest_ended",
            match result {
                evolite_api::NameState::Won { .. } => "won",
                evolite_api::NameState::Lost { .. } => "lost",
                evolite_api::NameState::Locked { .. } => "locked",
                _ => "open",
            },
        ),
        Event::AppRequest { request, .. } => ("app_request", outcome(request)),
        Event::PaymentPreview { result, .. } => ("payment_preview", outcome(result)),
        // What the coins are stays out: no outpoint, address or amount.
        Event::RegistrationCollateral { result, .. } => {
            ("registration_collateral", outcome(result))
        }
        // Only how the registration operation ended: no id, outpoint, key, secret, reason or sum.
        Event::RegistrationDraft { result, .. } => ("registration_draft", outcome(result)),
        Event::RegistrationPreview { result, .. } => ("registration_preview", outcome(result)),
        Event::RegistrationTransfer { result, .. } => ("registration_transfer", outcome(result)),
        Event::RegistrationTransferChecked { result, .. } => (
            "registration_transfer_checked",
            match result {
                Ok(evolite_api::registration::RegistrationTransferState::Pending) => "pending",
                Ok(evolite_api::registration::RegistrationTransferState::Confirmed { .. }) => {
                    "confirmed"
                }
                Ok(evolite_api::registration::RegistrationTransferState::NotFound) => "not_found",
                Err(_) => outcome(result),
            },
        ),
        Event::RegistrationSubmitted { result, .. } => (
            "registration_submitted",
            match result {
                Ok(evolite_api::registration::RegistrationSubmitResult::Sent { .. }) => "sent",
                Ok(evolite_api::registration::RegistrationSubmitResult::Unknown { .. }) => {
                    "unknown"
                }
                Ok(evolite_api::registration::RegistrationSubmitResult::Rejected { .. }) => {
                    "rejected"
                }
                Err(_) => outcome(result),
            },
        ),
        Event::RegistrationStatus { result, .. } => (
            "registration_status",
            match result {
                Ok(evolite_api::registration::RegistrationStatus::Pending) => "pending",
                Ok(evolite_api::registration::RegistrationStatus::Confirmed) => "confirmed",
                Ok(evolite_api::registration::RegistrationStatus::NotFound) => "not_found",
                Ok(evolite_api::registration::RegistrationStatus::Rejected { .. }) => "rejected",
                Err(_) => outcome(result),
            },
        ),
        Event::RegistrationSecret { result, .. } => ("registration_secret", outcome(result)),
        Event::Coins { result, .. } => ("coins", outcome(result)),
        Event::MasternodeRewards { result, .. } => ("masternode_rewards", outcome(result)),
        Event::RewardWithdrawalResult { result, .. } => (
            "reward_withdrawal",
            match result {
                Ok(evolite_api::WithdrawalState::Failed) => "failed",
                Ok(evolite_api::WithdrawalState::Complete) => "paid",
                Ok(_) => "submitted",
                Err(_) => outcome(result),
            },
        ),
        // Neither the fee nor the excess nor the coins: only how it ended.
        Event::MixedPreview { result, .. } => ("mixed_preview", outcome(result)),
        Event::MixedLockPreview { result, .. } => ("mixed_lock_preview", outcome(result)),
        Event::PhraseCheck(r) => ("phrase_check", outcome(r)),
        // A wrong passphrase is «wrong» as a wrong word is, so the journal does
        // not tell that the wallet has one.
        Event::PhraseChecked {
            wrong,
            passphrase_wrong,
        } => (
            "phrase_checked",
            if wrong.is_some() || *passphrase_wrong {
                "wrong"
            } else {
                "ok"
            },
        ),
        Event::TokenFound { result, .. } => ("token_found", outcome(result)),
        Event::Workshop { result, .. } => ("workshop", outcome(result)),
        Event::NameSuggestions { result, .. } => ("name_suggestions", outcome(result)),
    };
    Some(Record::Answer { what, outcome })
}

fn stage_name(stage: SyncStage) -> &'static str {
    match stage {
        SyncStage::Connecting => "connecting",
        SyncStage::Headers => "headers",
        SyncStage::Masternodes => "masternodes",
        SyncStage::Quorums => "quorums",
        SyncStage::Filters => "filters",
        SyncStage::Transactions => "transactions",
        SyncStage::Platform => "platform",
        SyncStage::ChainLock => "chainlock",
        SyncStage::Done => "done",
    }
}

/// The last snapshot's sync stage, peers, error and vault: a record only when one changes.
#[derive(Default)]
pub struct Watch {
    budget: Option<(u32, u64)>,
    stage: Option<(SyncStage, u32)>,
    error: Option<String>,
    vault: Option<VaultState>,
}

impl Watch {
    pub fn snapshot(&mut self, snapshot: &evolite_api::Snapshot) -> Vec<Record> {
        let mut out = Vec::new();
        let s = &snapshot.sync;
        let budget = &snapshot.core_budget;
        if matches!(
            budget.status,
            evolite_api::CoreBudgetStatus::Ready | evolite_api::CoreBudgetStatus::Incomplete
        ) {
            let proposals = u32::try_from(budget.proposals.len()).unwrap_or(u32::MAX);
            let votes = budget
                .proposals
                .iter()
                .map(|p| u64::from(p.tally.voters_regular) + u64::from(p.tally.voters_evo))
                .sum();
            if self.budget != Some((proposals, votes)) {
                self.budget = Some((proposals, votes));
                out.push(Record::Budget { proposals, votes });
            }
        } else if budget.status == evolite_api::CoreBudgetStatus::Disabled {
            self.budget = None;
        }
        if self.stage != Some((s.stage, s.core_peers)) {
            self.stage = Some((s.stage, s.core_peers));
            out.push(Record::Sync {
                stage: stage_name(s.stage),
                headers: s.headers_height,
                filters: s.filters_height,
                tip: s.tip_height,
                chainlocked: s.chainlocked,
                peers: s.core_peers,
            });
        }
        if s.error != self.error {
            self.error = s.error.clone();
            if let Some(text) = &s.error {
                out.push(Record::SyncError { text: text.clone() });
            }
        }
        if self.vault != Some(snapshot.vault) {
            self.vault = Some(snapshot.vault);
            out.push(Record::Vault {
                state: match snapshot.vault {
                    VaultState::NoWallet => "no_wallet",
                    VaultState::Locked => "locked",
                    VaultState::Unlocked => "unlocked",
                },
            });
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use evolite_api::DoneWhat;
    use evolite_api::{NoteText, Password, Source};

    #[test]
    fn proposal_diagnostics_hide_the_question_node_and_fund() {
        let spends = [
            Spend::CreateProposal {
                resume: Some([17; 32]),
                question: evolite_api::proposals::Question {
                    title: "sensitive-title".into(),
                    description: "sensitive-detail".into(),
                    url: Some("https://sensitive.invalid".into()),
                    ends_in_days: 14,
                    pass_percent: 67,
                    min_turnout_percent: 23,
                },
                fund_understood: true,
            },
            Spend::ProposalVote {
                proposal_id: "sensitive-poll".into(),
                nodes: vec!["sensitive-node".into()],
                choice: evolite_api::proposals::Answer::Yes,
                last_ok: false,
            },
        ];
        for op in spends {
            let json = command(&Command::Spend {
                op,
                password: None,
                ask: 31415,
                large_confirmed: false,
            })
            .fields()
            .to_string();
            assert!(
                !json.contains("sensitive")
                    && !json.contains("31415")
                    && !json.contains("50000000")
                    && !json.contains("0.5")
            );
        }
        let event = Event::Proposals {
            retries: vec![evolite_api::proposals::ProposalRetry {
                owner: "sensitive-owner".into(),
                hash: [17; 32],
                may_have_sent: true,
                end_date: 12345,
                question: evolite_api::proposals::Question {
                    title: "sensitive-title".into(),
                    description: "sensitive-body".into(),
                    url: None,
                    ends_in_days: 14,
                    pass_percent: 67,
                    min_turnout_percent: 23,
                },
            }],
            ask: 31415,
            ended: false,
            after: Some("sensitive-id".into()),
            result: Err(CoreError::Failed("sensitive-error".into())),
        };
        let json = answer(&event).unwrap().fields().to_string();
        assert!(!json.contains("sensitive") && !json.contains("31415"));
    }

    #[test]
    fn budget_diagnostics_do_not_serialize_inputs_or_identifiers() {
        let request = Command::BudgetVotePreview {
            ask: 31415,
            proposal: "sensitive-proposal".into(),
            outcome: evolite_api::BudgetOutcome::No,
            nodes: vec!["sensitive-node".into()],
        };
        assert_eq!(command_name(&request), "budget_vote_preview");
        let result = Event::BudgetProposalRetried {
            ask: 31415,
            hash: "sensitive-hash".into(),
            result: Err(CoreError::BudgetProposal(
                evolite_api::BudgetProposalError::SameNameInProgress {
                    hash: "sensitive-conflict".into(),
                },
            )),
        };
        for line in [command(&request), answer(&result).unwrap()] {
            let json = line.fields().to_string();
            assert!(!json.contains("sensitive") && !json.contains("31415"));
        }
    }

    #[test]
    fn reward_diagnostics_include_only_the_operation_and_outcome() {
        let asked = command(&Command::Spend {
            op: Spend::WithdrawRewards {
                review: None,
                pro_tx: "private-node-id".into(),
                to: "private-core-recipient".into(),
                amount: 23_456_789,
            },
            password: None,
            ask: 853_771,
            large_confirmed: false,
        });
        assert_eq!(
            asked,
            Record::Command {
                name: "withdraw_rewards"
            }
        );
        let result = answer(&Event::RewardWithdrawalResult {
            document_id: None,
            ask: Some(853_771),
            result: Ok(evolite_api::WithdrawalState::Failed),
        })
        .unwrap();
        let line = result.line(std::time::UNIX_EPOCH);
        assert!(line.contains("reward_withdrawal") && line.contains("failed"));
        for secret in [
            "private-node-id",
            "private-core-recipient",
            "23456789",
            "853771",
        ] {
            assert!(!line.contains(secret));
            assert!(!asked.line(std::time::UNIX_EPOCH).contains(secret));
        }
    }

    /// Registration commands and answers keep only the kind and outcome: no txid, id,
    /// outpoint, service, address, key, secret, reason, amount or password.
    #[test]
    #[allow(clippy::too_many_lines, reason = "one diagnostics scenario")]
    fn registration_diagnostics_include_only_the_operation_and_outcome() {
        use evolite_api::MasternodeKind;
        use evolite_api::registration::{
            OperatorSecret, RegistrationCollateralMethod, RegistrationDraft, RegistrationPreview,
            RegistrationStatus, RegistrationSubmitResult, RegistrationTerms, RegistrationTransfer,
            RegistrationTransferState,
        };
        let id = "ab12cd34ef56ab12cd34ef56ab12cd34ef56ab12cd34ef56ab12cd34ef56ab12";
        let outpoint = "12ef34ab56cd78ef90ab12cd34ef56ab12cd34ef56ab12cd34ef56ab12cd34ef:0";
        let address = "yMrDQWqicXKL8xdJg23oYVVqKNtm5AwvXQ";
        let service = "203.0.113.41:19999";
        let key = "8a".repeat(48);
        let secret = "cSecretRegistrationPhraseQZ";
        let reason = "bad-protx-collateral-QZ";
        let password = "hunter2QZ";
        let terms = RegistrationTerms {
            kind: MasternodeKind::Regular,
            method: RegistrationCollateralMethod::Existing,
            collateral: Some(outpoint.into()),
            service: service.into(),
            payout_address: Some(address.into()),
            operator: Some(key.clone()),
            operator_reward: 123,
        };
        let mut records: Vec<Record> = vec![
            command(&Command::PrepareRegistration {
                ask: 1,
                kind: MasternodeKind::Regular,
            }),
            command(&Command::PreviewRegistration {
                ask: 2,
                terms: terms.clone(),
            }),
            command(&Command::CancelRegistrationPreview { ticket: [7; 16] }),
            command(&Command::TransferRegistrationCollateral {
                ask: 3,
                password: Password::new(password.into()),
            }),
            command(&Command::CheckRegistrationTransfer {
                ask: 4,
                txid: id.into(),
            }),
            command(&Command::SubmitRegistration {
                ask: 5,
                ticket: [7; 16],
                password: Password::new(password.into()),
            }),
            command(&Command::ResendRegistration {
                ask: 6,
                id: id.into(),
                password: Password::new(password.into()),
            }),
            command(&Command::CheckRegistrationStatus {
                ask: 7,
                id: id.into(),
            }),
            command(&Command::RevealRegistrationSecret {
                ask: 8,
                password: Password::new(password.into()),
            }),
        ];
        records.extend([
            answer(&Event::RegistrationDraft {
                ask: 1,
                result: Ok(RegistrationDraft {
                    kind: MasternodeKind::Regular,
                    owner: key.clone(),
                    voting: key.clone(),
                    operator: key.clone(),
                    platform_node_id: Some(key.clone()),
                    payout_address: address.into(),
                    collateral_address: address.into(),
                }),
            })
            .unwrap(),
            answer(&Event::RegistrationPreview {
                ask: 2,
                result: Ok(RegistrationPreview {
                    ticket: [7; 16],
                    kind: MasternodeKind::Regular,
                    method: RegistrationCollateralMethod::Existing,
                    collateral_outpoint: Some(outpoint.into()),
                    owner: [1; 20],
                    voting: [2; 20],
                    operator: key.clone(),
                    service: service.into(),
                    payout_address: address.into(),
                    operator_reward: 123,
                    fee_duffs: 4_321,
                    platform_node_id: None,
                    platform_ports: None,
                }),
            })
            .unwrap(),
            answer(&Event::RegistrationTransfer {
                ask: 3,
                result: Ok(RegistrationTransfer {
                    txid: id.into(),
                    outpoint: Some(outpoint.into()),
                }),
            })
            .unwrap(),
            answer(&Event::RegistrationTransferChecked {
                ask: 4,
                txid: id.into(),
                result: Ok(RegistrationTransferState::Confirmed {
                    outpoint: outpoint.into(),
                }),
            })
            .unwrap(),
            answer(&Event::RegistrationSubmitted {
                ask: 5,
                result: Ok(RegistrationSubmitResult::Sent { id: id.into() }),
            })
            .unwrap(),
            answer(&Event::RegistrationSubmitted {
                ask: 6,
                result: Ok(RegistrationSubmitResult::Unknown { id: id.into() }),
            })
            .unwrap(),
            answer(&Event::RegistrationSubmitted {
                ask: 7,
                result: Ok(RegistrationSubmitResult::Rejected {
                    reason: reason.into(),
                }),
            })
            .unwrap(),
            answer(&Event::RegistrationStatus {
                ask: 8,
                id: id.into(),
                result: Ok(RegistrationStatus::Rejected {
                    reason: reason.into(),
                }),
            })
            .unwrap(),
            answer(&Event::RegistrationSecret {
                ask: 9,
                result: Ok(OperatorSecret::new(evolite_api::Zeroizing::new(
                    secret.into(),
                ))),
            })
            .unwrap(),
        ]);
        let names = [
            "prepare_registration",
            "preview_registration",
            "cancel_registration_preview",
            "transfer_registration_collateral",
            "check_registration_transfer",
            "submit_registration",
            "resend_registration",
            "check_registration_status",
            "reveal_registration_secret",
            "registration_draft",
            "registration_preview",
            "registration_transfer",
            "registration_transfer_checked",
            "registration_submitted",
            "registration_secret",
            "sent",
            "unknown",
            "rejected",
        ];
        let mut lines = Vec::new();
        for record in records {
            let line = record.line(std::time::UNIX_EPOCH);
            assert!(!line.contains("123") && !line.contains("4321"), "{line}");
            for needle in [
                id, outpoint, address, service, "8a8a", secret, reason, password,
            ] {
                assert!(!line.contains(needle), "{line}");
            }
            lines.push(line);
        }
        for name in names {
            assert!(lines.iter().any(|l| l.contains(name)), "missing {name}");
        }
    }

    /// The answer's outcome says which read failed — group, contract, enc_keys —
    /// with no id.
    #[test]
    fn a_failed_connect_read_is_named_by_its_stage() {
        use evolite_api::{AppLinkRefusal, ConnectRead};
        for (stage, code) in [
            (ConnectRead::Group, "app_link_read_group"),
            (ConnectRead::Contract, "app_link_read_contract"),
            (ConnectRead::EncKeys, "app_link_read_enc_keys"),
        ] {
            let error = CoreError::AppLink(AppLinkRefusal::ReadFailed {
                stage,
                undecoded: true,
                id: "8mjmcXmfLyFAX6BkawQbiuWUaNXyN3T7cSKTdTXhpDVU".into(),
                details: "decoding".into(),
                link: "dashpay://connect?v=2".into(),
            });
            assert_eq!(error_kind(&error), code);
        }
        assert_eq!(
            error_kind(&CoreError::AppLink(evolite_api::AppLinkRefusal::Stale)),
            "app_link"
        );
    }

    #[test]
    fn a_command_is_its_name_and_nothing_of_what_it_carries() {
        let record = command(&Command::Spend {
            op: Spend::Send {
                coins: None,
                fee_rate: None,
                fee_shown: None,
                id: 0,
                from: Source::Core,
                to: "yMrDQWqicXKL8xdJg23oYVVqKNtm5AwvXQ".into(),
                amount: 25_000_000,
                note: Some(NoteText("For the logo ZQX".into())),
                rate: None,
            },
            password: Some(Password::new("hunter2".into())),
            ask: 0,
            large_confirmed: false,
        });
        assert_eq!(record, Record::Command { name: "send" });
        let line = record.line(std::time::UNIX_EPOCH);
        for secret in ["yMrDQ", "25000000", "hunter2", "ZQX"] {
            assert!(!line.contains(secret), "{line}");
        }
        let note = command(&Command::SetNote {
            key: "core:ab12".into(),
            text: NoteText("For the logo ZQX".into()),
        });
        assert_eq!(note, Record::Command { name: "set_note" });
        let line = note.line(std::time::UNIX_EPOCH);
        assert!(!line.contains("ZQX") && !line.contains("ab12"), "{line}");
        // Neither the operation nor its category, asked or answered.
        let tax = command(&Command::SetTaxTransfer {
            key: "core:cd34QZ".into(),
            transfer: true,
            default_transfer: false,
        });
        assert_eq!(
            tax,
            Record::Command {
                name: "set_tax_transfer"
            }
        );
        let done = answer(&Event::Done {
            what: DoneWhat::TaxCategory,
            result: Ok(()),
            ask: None,
        })
        .unwrap();
        for line in [
            tax.line(std::time::UNIX_EPOCH),
            done.line(std::time::UNIX_EPOCH),
        ] {
            for secret in ["cd34QZ", "core:", "true"] {
                assert!(!line.contains(secret), "{line}");
            }
        }
        // No token id, recipient, amount or word looked for.
        let send = command(&Command::Spend {
            op: Spend::SendToken {
                token_id: "7Hq2TokQZ".into(),
                to: "@kestrel7".into(),
                amount: 125_000,
            },
            password: Some(Password::new("hunter2".into())),
            ask: 0,
            large_confirmed: false,
        });
        assert_eq!(send, Record::Command { name: "send_token" });
        let search = command(&Command::SearchTokens {
            keyword: "coffeeqz".into(),
        });
        assert_eq!(
            search,
            Record::Command {
                name: "search_tokens"
            }
        );
        for record in [send, search] {
            let line = record.line(std::time::UNIX_EPOCH);
            for secret in ["7Hq2", "kestrel7", "125000", "hunter2", "coffeeqz"] {
                assert!(!line.contains(secret), "{line}");
            }
        }
    }

    /// The app commands are their names only: no app, contract or label.
    #[test]
    fn an_apps_commands_are_names_only() {
        let disconnect = command(&Command::Spend {
            op: Spend::DisconnectApp {
                id: "YapprQZ5contract".into(),
            },
            password: Some(Password::new("hunter2".into())),
            ask: 0,
            large_confirmed: false,
        });
        let budgets = command(&Command::ReadAppBudgets {
            id: "YapprQZ5contract".into(),
        });
        for record in [disconnect, budgets] {
            let line = record.line(std::time::UNIX_EPOCH);
            for secret in ["Yappr", "QZ5", "hunter2"] {
                assert!(!line.contains(secret), "{line}");
            }
        }
    }

    /// A private key's command and answer are their names and the outcome:
    /// no identity, key, WIF, hex or password in the line.
    #[test]
    fn a_private_key_is_never_in_the_journal() {
        let wif = "cMahea7zqjxrtgAbB7LSGbcQUr1uX1ojuat9jZodMN87JcbXMTcA";
        let hex = "0000000000000000000000000000000000000000000000000000000000000001";
        let asked = command(&Command::RevealIdentityKey {
            identity: "HFZQD1nBpi".into(),
            key_id: 2,
            password: Password::new("hunter2".into()),
        });
        let shown = answer(&Event::IdentityKeyRevealed(Ok(evolite_api::RevealedKey {
            identity: "HFZQD1nBpi".into(),
            key_id: 2,
            wif: evolite_api::Zeroizing::new(wif.into()),
            hex: evolite_api::Zeroizing::new(hex.into()),
        })))
        .unwrap();
        assert_eq!(
            shown,
            Record::Answer {
                what: "identity_key_revealed",
                outcome: "ok"
            }
        );
        for record in [asked, shown] {
            let line = record.line(std::time::UNIX_EPOCH);
            for secret in [wif, "cMahea", "00000001", "HFZQD1", "hunter2"] {
                assert!(!line.contains(secret), "{line}");
            }
        }
    }

    #[test]
    fn an_answer_is_its_kind_and_how_it_ended() {
        let done = Event::Done {
            what: DoneWhat::Send,
            result: Err(CoreError::Failed("insufficient funds at yMrDQ…".into())),
            ask: None,
        };
        assert_eq!(
            answer(&done),
            Some(Record::Answer {
                what: "send",
                outcome: "failed"
            })
        );
        let art = Event::Art {
            art: "k".into(),
            side: 64,
            partial: false,
            result: Err(CoreError::Failed(
                tr!("the picture takes too long to draw").into(),
            )),
        };
        assert_eq!(answer(&art), Some(Record::Art { reason: "timeout" }));
        // Every reason `art.rs` gives is told apart.
        for (text, reason) in [
            (tr!("the picture is too large"), "limit"),
            (tr!("the picture's format is not supported"), "unsupported"),
            (tr!("the picture is damaged"), "invalid"),
            (tr!("the renderer stopped"), "crashed"),
        ] {
            assert_eq!(
                art_reason(&CoreError::Failed(text.into())),
                reason,
                "{text}"
            );
        }
    }

    /// A payment from «Mixed» and its review are journalled by name and
    /// outcome only — no address, amount, excess or coin.
    #[test]
    fn a_mixed_payment_is_journalled_without_amounts_or_coins() {
        let send = command(&Command::Spend {
            op: Spend::SendMixed {
                id: 0,
                to: "yMrDQWqicXKL8xdJg23oYVVqKNtm5AwvXQ".into(),
                amount: 25_000_000,
                note: Some(NoteText("For the logo ZQX".into())),
                rate: None,
                accept_excess: 41_999,
            },
            password: Some(Password::new("hunter2".into())),
            ask: 0,
            large_confirmed: false,
        });
        assert_eq!(send, Record::Command { name: "send_mixed" });
        let preview = command(&Command::PreviewMixed {
            ask: 1,
            to: "yMrDQWqicXKL8xdJg23oYVVqKNtm5AwvXQ".into(),
            amount: 25_000_000,
        });
        assert_eq!(
            preview,
            Record::Command {
                name: "preview_mixed"
            }
        );
        let quoted = answer(&Event::MixedPreview {
            ask: 1,
            result: Ok(evolite_api::MixedQuote {
                amount: 25_000_000,
                fee: 374,
                excess: 41_999,
                rule: evolite_api::MixedExcess::Confirm,
                coins: 3,
                suggested: None,
            }),
        })
        .expect("an answer");
        for line in [send, preview, quoted].map(|r| r.line(std::time::UNIX_EPOCH)) {
            for secret in ["yMrDQ", "25000000", "41999", "374", "hunter2", "ZQX"] {
                assert!(!line.contains(secret), "{line}");
            }
        }
    }

    /// Every structured shared refusal has its own stable safe code, with no parameters.
    #[test]
    fn every_shared_refusal_has_a_safe_code() {
        use SharedError as E;
        use SharedRegistrationProblem as R;
        use SharedSharesProblem as S;
        let every = vec![
            E::FileUnreadable,
            E::FileTooLarge,
            E::NotUtf8,
            E::InvalidJson,
            E::NotSession,
            E::UnsupportedVersion,
            E::WrongNetwork,
            E::MalformedField("field-secret"),
            E::Labels,
            E::BadSignature { share: 77 },
            E::SessionMissing,
            E::InvalidRegistrationId,
            E::InvalidHeight,
            E::OtherSession,
            E::OlderRevision,
            E::Conflict,
            E::RowChanged,
            E::ContributionChanged,
            E::NotEditable,
            E::NotFrozen,
            E::MissingFundingInput,
            E::InvalidProtX,
            E::ConsentHash,
            E::FundingMismatch,
            E::InvalidSessionTransaction,
            E::Edited,
            E::ProposalChanged,
            E::ProposalNotAwaitingConsent,
            E::ProposalNotCombined,
            E::ProposalFeeChanged,
            E::RegistrationInvalid(R::Version),
            E::RegistrationInvalid(R::NotRegular),
            E::RegistrationInvalid(R::Mode),
            E::RegistrationInvalid(R::NotShared),
            E::RegistrationInvalid(R::ExternalCollateral),
            E::RegistrationInvalid(R::OwnerKey),
            E::RegistrationInvalid(R::Payouts),
            E::RegistrationInvalid(R::KeyNull),
            E::RegistrationInvalid(R::Shares(S::Count)),
            E::RegistrationInvalid(R::Shares(S::Amount)),
            E::RegistrationInvalid(R::Shares(S::AmountSum)),
            E::RegistrationInvalid(R::Shares(S::EarlyPeriod)),
            E::RegistrationInvalid(R::Shares(S::KeyNull)),
            E::RegistrationInvalid(R::Shares(S::DupKey)),
            E::RegistrationInvalid(R::Shares(S::DupRefund)),
            E::RegistrationInvalid(R::Shares(S::Payee)),
            E::RegistrationInvalid(R::Shares(S::PayeeReuse)),
            E::RegistrationInvalid(R::Shares(S::Penalty)),
            E::NotSharedRegistration,
            E::WalletNotReady,
            E::NoOwnShare,
            E::NoOwnContribution,
            E::NoContributionInputs,
            E::UnknownShare,
            E::OwnerKeyUnavailable,
            E::NotShareOwner,
            E::MalformedAddress("address-secret"),
            E::AddressNotInWallet,
            E::MalformedContributionInput,
            E::CoinUnavailable,
            E::DuplicateCoin,
            E::AmountOutOfRange,
            E::InvalidAmount("amount-secret"),
            E::InsufficientCoins,
            E::FeeAbove {
                fee: 987654321,
                max: 12345,
            },
            E::ShareNotAsAgreed,
            E::UnexpectedOutput { index: 4321 },
            E::MissingOutput,
            E::ConsentIncomplete,
            E::InvalidConsent,
            E::OfferTimeLocked,
            E::NoCoinsChosen,
            E::CoinNotOurs,
            E::CoinNoKeyPath,
            E::CoinNotSpent,
            E::CoinSpentTwice,
            E::CoinAlreadySigned,
            E::CoinNotChosen,
            E::SigningFailed,
            E::RewardAddressInvalid,
            E::RewardAddressNotP2pkhP2sh,
            E::RewardAddressUnchanged,
            E::RewardAddressReused,
            E::RewardReviewStale,
            E::NoSpendableCoins,
            E::RewardUpdateInvalid,
            E::InvalidDissolutionFee,
            E::ShareDoesNotCoverPenaltyAndFee,
            E::MissingCollateral,
            E::CollateralMismatch,
            E::InvalidEarlyPeriod,
            E::InvalidDissolution,
            E::DissolutionTermsChanged,
            E::CoinReservedElsewhere,
            E::ReservationUnavailable,
            E::NoReservedCoins,
            E::CoinsNotReserved,
            E::ReservedCoinUnavailable,
            E::InvalidCoinOutpoint,
            E::DeclineFailed,
            E::NotTestnet,
            E::V24Inactive,
            E::HeadersNotSynced,
            E::MasternodeListNotSynced,
            E::MasternodeListUnavailable,
            E::RegistrationNotInActiveList,
            E::RegistrationUnavailable,
            E::RegistrationNotConfirmed,
            E::RegistrationConflicting,
            E::BuildFailed,
            E::Internal,
        ];
        let mut seen = std::collections::BTreeSet::new();
        for error in every {
            let code = error_kind(&CoreError::Shared(error.clone()));
            assert!(code.starts_with("shared_"), "{error:?} -> {code}");
            assert!(seen.insert(code), "duplicate code {code} for {error:?}");
            for secret in [
                "field-secret",
                "address-secret",
                "amount-secret",
                "987654321",
                "4321",
                "77",
            ] {
                assert!(!code.contains(secret), "{code}");
            }
        }
    }

    /// Shared commands and answers are journalled by name and safe code only: no review
    /// fields, password, amount, address or transaction id.
    #[test]
    fn shared_commands_and_answers_keep_their_contents_out_of_diagnostics() {
        let review = evolite_api::SharedRewardReview {
            pro_tx: "secret-txid".into(),
            share_index: 3,
            old_reward_address: "secret-old-address".into(),
            reward_address: "secret-new-address".into(),
            inputs: vec![evolite_api::SharedRewardInput {
                outpoint: "secret-outpoint".into(),
                amount: 55_555_555,
            }],
            input_total: 55_555_555,
            change_address: Some("secret-change".into()),
            change_amount: 44_444_444,
            fee: 123_456,
            fee_rate: 1,
            digest: "secret-digest".into(),
        };
        let prepared = command(&Command::PrepareSharedReward {
            ask: 88,
            approved: review,
            password: Password::new("hunter2".into()),
        });
        let reviewed = command(&Command::ReviewSharedReward {
            ask: 89,
            pro_tx: "secret-txid".into(),
            share_index: 3,
            reward_address: "secret-new-address".into(),
        });
        for (record, name) in [
            (prepared, "prepare_shared_reward"),
            (reviewed, "review_shared_reward"),
        ] {
            assert_eq!(record, Record::Command { name });
            let line = record.line(std::time::UNIX_EPOCH);
            for secret in [
                "secret-", "55555555", "44444444", "123456", "hunter2", "88", "89",
            ] {
                assert!(!line.contains(secret), "{line}");
            }
        }
        let refused = answer(&Event::SharedRewardPrepared(
            88,
            Err(CoreError::Shared(SharedError::FeeAbove {
                fee: 123_456,
                max: 1_000,
            })),
        ))
        .unwrap();
        assert_eq!(
            refused,
            Record::Answer {
                what: "shared_reward_prepared",
                outcome: "shared_fee_above"
            }
        );
        let reviewed = answer(&Event::SharedRewardReviewed(
            89,
            Err(CoreError::Shared(SharedError::MalformedAddress(
                "secret-address-secret",
            ))),
        ))
        .unwrap();
        assert_eq!(
            reviewed,
            Record::Answer {
                what: "shared_reward_reviewed",
                outcome: "shared_malformed_address"
            }
        );
        for line in [
            refused.line(std::time::UNIX_EPOCH),
            reviewed.line(std::time::UNIX_EPOCH),
        ] {
            for secret in ["secret-", "123456", "1000", "88", "89"] {
                assert!(!line.contains(secret), "{line}");
            }
        }
    }

    /// AC-T9: a name's give-up, its choices and its outcome are journalled by kind and outcome
    /// only - never the label, identity, document id, amount or password.
    #[test]
    fn a_name_give_up_is_journalled_without_its_name_or_documents() {
        let asked = command(&Command::GiveUpChoices {
            ask: 47,
            label: "AliceQZ".into(),
        });
        assert_eq!(
            asked,
            Record::Command {
                name: "give_up_choices"
            }
        );
        let free = command(&Command::Spend {
            op: Spend::GiveUpName {
                label: "AliceQZ".into(),
                document_id: "DocQZ5".into(),
                close: false,
                close_confirmed: false,
            },
            password: Some(Password::new("hunter2".into())),
            ask: 0,
            large_confirmed: false,
        });
        assert_eq!(
            free,
            Record::Command {
                name: "give_up_name_free"
            }
        );
        let close = command(&Command::Spend {
            op: Spend::GiveUpName {
                label: "AliceQZ".into(),
                document_id: "DocQZ5".into(),
                close: true,
                close_confirmed: true,
            },
            password: Some(Password::new("hunter2".into())),
            ask: 0,
            large_confirmed: false,
        });
        assert_eq!(
            close,
            Record::Command {
                name: "give_up_name_close"
            }
        );
        let read = answer(&Event::GiveUpChoices {
            ask: 47,
            label: "AliceQZ".into(),
            result: Ok(evolite_api::GiveUpChoices {
                document_id: "DocQZ5".into(),
                can_free: true,
                can_close: true,
                next_primary: Some("BobQZ".into()),
                last_name: false,
                fee: Some(20_000),
            }),
        })
        .expect("an answer");
        assert_eq!(
            read,
            Record::Answer {
                what: "give_up_choices",
                outcome: "ok"
            }
        );
        let failed = answer(&Event::GiveUpChoices {
            ask: 47,
            label: "AliceQZ".into(),
            result: Err(CoreError::NetworkNotReady { needs: 15 }),
        })
        .expect("an answer");
        assert_eq!(
            failed,
            Record::Answer {
                what: "give_up_choices",
                outcome: "network_not_ready"
            }
        );
        let done = answer(&Event::Done {
            what: DoneWhat::Name,
            result: Ok(()),
            ask: None,
        })
        .expect("an answer");
        assert_eq!(
            done,
            Record::Answer {
                what: "name",
                outcome: "ok"
            }
        );
        for line in [asked, free, close, read, failed, done].map(|r| r.line(std::time::UNIX_EPOCH))
        {
            for secret in ["AliceQZ", "BobQZ", "DocQZ5", "20000", "hunter2"] {
                assert!(!line.contains(secret), "{line}");
            }
        }
    }
}

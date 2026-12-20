//! Convert typed failures at the UI boundary. Never display raw peer or RPC messages.
use super::labels;
use super::layout::*;
use super::{ProposalState, Step};
use crate::components::Assets;
use crate::context::Ctx;
use egui::Ui;
use evolite_api::Network;
use evolite_api::{
    BudgetProposalBlock as Block, BudgetProposalError as Error, BudgetProposalFieldError as Field,
    BudgetProposalSelectionError as Selection, CoreBudgetStatus, CoreError,
};

pub(super) fn from_core(error: &CoreError) -> Error {
    use evolite_api::BudgetError;
    match error {
        CoreError::BudgetProposal(issue) => issue.clone(),
        CoreError::Budget(BudgetError::Storage) => Error::Storage,
        CoreError::Budget(
            BudgetError::Unavailable | BudgetError::Offline | BudgetError::Malformed,
        ) => Error::ReadUnavailable,
        CoreError::Budget(BudgetError::Disabled) => Error::FeatureOff,
        CoreError::Budget(BudgetError::Syncing) => Error::NotSynced,
        CoreError::Budget(BudgetError::NoPeers) => Error::NoPeers,
        CoreError::Budget(BudgetError::InFlight) => Error::InFlight,
        CoreError::NotSynced => Error::NotSynced,
        CoreError::NotAvailable(_) => Error::ReadUnavailable,
        CoreError::BadAmount => Error::InvalidFields(vec![Field::PaymentAmount]),
        CoreError::BadAddress => Error::InvalidFields(vec![Field::PaymentAddress]),
        CoreError::Unclear | CoreError::UnclearWhich | CoreError::PaymentOnItsWay => {
            Error::BroadcastUnknown
        }
        _ => Error::Changed,
    }
}

pub(super) fn from_block(block: &Block) -> Error {
    match block {
        Block::FeatureOff => Error::FeatureOff,
        Block::ReconciliationConflict => Error::ReconciliationConflict,
        Block::DisabledOnMainnet => Error::DisabledOnMainnet,
        Block::ReadUnavailable => Error::ReadUnavailable,
        Block::NotSynced => Error::NotSynced,
        Block::NoFunds { need, have } => Error::NoFunds {
            need: *need,
            have: *have,
        },
        Block::InsufficientSelectedFunds { need, have } => Error::InsufficientSelectedFunds {
            need: *need,
            have: *have,
        },
        Block::SelectedCoinUnavailable => Error::SelectedCoinUnavailable,
        Block::InvalidCoinSelection => Error::InvalidCoinSelection,
        Block::FeeTooHigh => Error::FeeTooHigh,
        Block::SameNameInProgress { hash } => Error::SameNameInProgress { hash: hash.clone() },
        Block::FirstPaymentDeadline => Error::FirstPaymentDeadline,
        Block::NoPeers => Error::NoPeers,
        Block::InFlight => Error::InFlight,
        Block::RpcNotConfigured => Error::RpcNotConfigured,
        Block::RpcUnavailable => Error::RpcUnavailable,
    }
}

pub(super) fn selection_error(selection: Selection) -> Error {
    match selection {
        Selection::InsufficientSelectedFunds { need, have } => {
            Error::InsufficientSelectedFunds { need, have }
        }
        Selection::SelectedCoinUnavailable => Error::SelectedCoinUnavailable,
        Selection::InvalidCoinSelection => Error::InvalidCoinSelection,
        Selection::FeeTooHigh => Error::FeeTooHigh,
    }
}

pub(super) fn field_text(issue: Field) -> &'static str {
    match issue {
        Field::Name => labels::UP_TO_40_CHARACTERS,
        Field::Url => labels::INVALID_URL,
        Field::PaymentAddress => labels::WRONG_PAYMENT_ADDRESS,
        Field::PaymentAmount => tr!("Enter an amount greater than 0"),
        Field::PaymentAmountTooLarge => tr!("Payment amount cannot exceed 21,000,000 DASH"),
        Field::TotalAmountTooLarge => tr!(
            "The total payout amount is too large. Reduce the amount or the number of payments."
        ),
        Field::PaymentCount => labels::PAYMENT_COUNT_RANGE,
        Field::FirstPayment => {
            tr!("The first payment deadline has passed. Choose another first payment.")
        }
        Field::PayloadTooLarge => tr!("The proposal data is longer than 512 bytes"),
        Field::Json => {
            tr!("Check the details before making a new attempt.")
        }
        Field::CoinSelection => tr!("The selected coins cannot be used. Select coins again."),
    }
}

pub(crate) fn proposal_error(error: &Error) -> String {
    match error {
        Error::InvalidFields(fields) => fields.first().copied().map_or(
            tr!("Check the details before making a new attempt."),
            field_text,
        ),
        Error::NotSynced => labels::WALLET_IS_NOT_SYNCED,
        Error::ReconciliationConflict => labels::RECONCILIATION_CONFLICT,
        Error::NoFunds { need, have } => {
            return labels::need_funds(dash(*need), dash(*have));
        }
        Error::InsufficientSelectedFunds { need, have } => {
            return labels::need_selected(dash(*need), dash(*have));
        }
        Error::SelectedCoinUnavailable => labels::STALE_COIN,
        Error::InvalidCoinSelection => field_text(Field::CoinSelection),
        Error::FeeTooHigh => tr!("The network fee is too high. Choose a coin selection again."),
        Error::FirstPaymentDeadline => field_text(Field::FirstPayment),
        Error::PlanExpired => labels::PLAN_EXPIRED,
        Error::SameNameInProgress { .. } => labels::NAME_IN_PROGRESS,
        Error::Changed => labels::PREVIEW_OUT_OF_DATE,
        Error::FeeChanged => labels::THE_FEE_CHANGED,
        Error::NoPeers => labels::NO_P2P_PEERS_AVAILABLE,
        Error::InFlight => tr!("Please wait for the current step to finish."),
        Error::BroadcastRejected => tr!("Rejected"),
        Error::BroadcastUnknown => labels::SUBMISSION_OUTCOME_UNKNOWN,
        Error::NotConfirmed => tr!("Not confirmed"),
        Error::FeeFailed => labels::DEPOSIT_FAILED,
        Error::Expired => labels::EXPIRED,
        Error::FeatureOff => labels::FEATURE_OFF,
        Error::DisabledOnMainnet => labels::MAINNET_OFF,
        Error::ReadUnavailable => labels::READ_UNAVAILABLE,
        Error::RpcNotConfigured => labels::RPC_IS_NOT_CONFIGURED,
        Error::RpcUnavailable => labels::NODE_UNAVAILABLE,
        Error::RpcTimeout => labels::CONNECTION_TIMED_OUT,
        Error::RpcAuthFailed => labels::AUTHENTICATION_FAILED,
        Error::RpcWrongNetwork => labels::WRONG_NETWORK,
        Error::RpcNotSynced => labels::NODE_IS_NOT_SYNCED,
        Error::RpcUnsupported => labels::UNSUPPORTED_CORE_VERSION,
        Error::RpcCollateralNotFound => labels::RPC_MISSING_DEPOSIT,
        Error::RpcRejected => labels::NODE_REJECTED_THE_OBJECT,
        Error::RpcBadResponse => labels::INVALID_NODE_RESPONSE,
        Error::RpcConsentRequired => labels::REMOTE_CONSENT_REQUIRED,
        Error::Storage => tr!("Not saved"),
        Error::SigningFailed => tr!("Could not sign the proposal. Nothing was sent."),
    }
    .to_owned()
}

impl ProposalState {
    pub(super) fn gate(&mut self, ui: &mut Ui, a: &mut Assets, cx: &mut Ctx<'_>) {
        let p = a.p;
        let budget = &cx.snap.core_budget;
        let mainnet = cx.snap.network == Network::Mainnet && !crate::is_demo(cx.snap);
        let syncing = !mainnet
            && matches!(
                budget.status,
                CoreBudgetStatus::Idle | CoreBudgetStatus::Syncing
            );
        let reason = if mainnet {
            Error::DisabledOnMainnet
        } else {
            match budget.proposal_creation.disabled_reason.as_ref() {
                Some(block) => from_block(block),
                None if !budget.proposal_creation.enabled => Error::ReadUnavailable,
                None => Error::FeatureOff,
            }
        };
        header(ui, &p, &labels::breadcrumb(), "", budget);
        body(ui, &p, "proposal_disabled", |ui| {
            panel(ui, &p, |ui| {
                if cx.snap.wallet.is_none() {
                    heading(
                        ui,
                        &p,
                        tr!("The wallet is unavailable. Unlock it and try again."),
                    );
                    return;
                }
                if syncing && reason == Error::ReadUnavailable {
                    heading(ui, &p, tr!("Checking the masternode list…"));
                    line(ui, &p, tr!("Data will update after verification."));
                    return;
                }
                heading(ui, &p, &proposal_error(&reason));
                let explanation = match reason {
                    Error::DisabledOnMainnet => labels::MAINNET_DETAIL,
                    Error::ReadUnavailable => labels::READ_UNAVAILABLE_DETAIL,
                    Error::FeatureOff => labels::FEATURE_OFF_DETAIL,
                    _ => return,
                };
                line(ui, &p, explanation);
            });
        });
        let retry = !syncing && matches!(reason, Error::ReadUnavailable | Error::NotSynced);
        let label = if retry { tr!("Try again") } else { "" };
        match footer(ui, a, labels::BACK_TO_BUDGET, label, retry) {
            Press::Back => self.step = Step::Closed,
            Press::Proceed => super::super::refresh(cx, None, true),
            Press::None => {}
        }
    }
}

#[test]
fn shared_budget_failures_do_not_impersonate_changed_proposal_fields() {
    use evolite_api::BudgetError;
    for (source, expected) in [
        (BudgetError::Storage, Error::Storage),
        (BudgetError::Unavailable, Error::ReadUnavailable),
        (BudgetError::Offline, Error::ReadUnavailable),
        (BudgetError::Malformed, Error::ReadUnavailable),
        (BudgetError::Disabled, Error::FeatureOff),
        (BudgetError::Syncing, Error::NotSynced),
        (BudgetError::NoPeers, Error::NoPeers),
        (BudgetError::Changed, Error::Changed),
        (BudgetError::InFlight, Error::InFlight),
    ] {
        assert!(from_core(&CoreError::Budget(source)) == expected);
    }
}

//! Core budget proposal creation and recovery. Public status comes from the snapshot.
mod editor;
mod feedback;
mod labels;
mod layout;
mod review;
mod rpc;
mod status;
#[cfg(test)]
mod tests;

pub(crate) use feedback::proposal_error;

use super::next_ask;
use crate::components::{Assets, spend_flow::SpendFlow};
use crate::context::Ctx;
use egui::Ui;
use evolite_api::{
    BudgetProposalCreation, BudgetProposalError, BudgetProposalPreview, BudgetProposalSubmitState,
    Command, CoreError, DoneWhat, Event, Network, ProposalCoinSelection, ProposalDraft,
    ProposalOutpoint, Snapshot, Spend,
};

#[derive(Default, PartialEq, Eq)]
enum Step {
    #[default]
    Closed,
    Open,
    Fresh,
    Form,
    Discard {
        draft_id: String,
        previous: Option<String>,
    },
    Coins,
    Config,
    #[cfg(feature = "dev-tools")]
    ReadOnlyRpc,
    Review,
    Stale,
    Sign,
    Mine,
    Votes,
    Status(String),
    NewDeposit(String),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Purpose {
    Save,
    BackgroundSave,
    Estimate,
    Review,
}

#[derive(Default)]
enum DraftSave {
    #[default]
    Clean,
    Edited(std::time::Instant),
    Restore,
    Closing,
    Failed,
}

enum Pending {
    Discard,
    ReviewedSnapshot,
    // A superseded preview can still write the wallet draft. Wait for it before
    // sending the replacement, but never use its result to authorize a transition.
    Superseded(u64),
    Preview {
        ask: u64,
        draft: ProposalDraft,
        purpose: Purpose,
    },
    SavingConfig {
        ask: u64,
        check: bool,
    },
    CheckingRpc(u64),
    Retry {
        ask: u64,
        hash: String,
    },
}

#[derive(Default)]
pub(super) struct ProposalState {
    step: Step,
    edit: editor::Edit,
    save: DraftSave,
    selection: Vec<ProposalOutpoint>,
    rpc: rpc::Settings,
    preview: Option<BudgetProposalPreview>,
    reviewed_draft: Option<String>,
    transport: Option<BudgetProposalSubmitState>,
    flow: SpendFlow<String>,
    pending: Option<Pending>,
    error: Option<BudgetProposalError>,
    #[cfg(feature = "dev-tools")]
    preset_name: Option<String>,
}

impl ProposalState {
    // Sidebar navigation within one wallet may retain unfinished edits. Never
    // carry a preview, a signing flow or RPC settings across that boundary.
    pub(super) fn take_unsaved_form(&mut self) -> Self {
        if self.step == Step::Coins {
            self.leave_coins();
        }
        let pending = match self.pending.take() {
            Some(Pending::Preview { ask, draft, .. }) => Some(Pending::Preview {
                ask,
                draft,
                purpose: Purpose::BackgroundSave,
            }),
            Some(Pending::Superseded(ask)) => Some(Pending::Superseded(ask)),
            _ => None,
        };
        if pending.is_none() && matches!(self.save, DraftSave::Clean) {
            return Self::default();
        }
        Self {
            step: Step::Form,
            edit: std::mem::take(&mut self.edit),
            error: if matches!(self.save, DraftSave::Failed) {
                self.error.take()
            } else {
                None
            },
            save: std::mem::take(&mut self.save),
            pending,
            ..Self::default()
        }
    }

    pub(super) fn open_create(&mut self) {
        *self = Self {
            step: Step::Open,
            ..Self::default()
        };
    }

    pub(super) fn open_mine(&mut self) {
        *self = Self {
            step: Step::Mine,
            ..Self::default()
        };
    }

    #[cfg(feature = "dev-tools")]
    pub(super) fn preset(&mut self, name: &str) {
        if !name.starts_with("budget-proposal-") {
            return;
        }
        self.open_create();
        self.preset_name = Some(name.to_owned());
    }

    #[cfg(all(test, demo_core, feature = "dev-tools"))]
    pub(super) fn flows(&mut self) -> Vec<&mut dyn crate::components::spend_flow::AnyFlow> {
        vec![&mut self.flow]
    }

    fn initialize(&mut self, creation: &BudgetProposalCreation) {
        self.edit = editor::Edit::restore(creation);
        self.step = Step::Form;
        #[cfg(feature = "dev-tools")]
        if let Some(name) = self.preset_name.take() {
            self.preview = creation
                .draft
                .as_ref()
                .and_then(|d| d.preview_state.clone());
            self.transport = Some(creation.submit.clone());
            self.reviewed_draft = creation.draft.as_ref().map(|d| d.draft_id.clone());
            match name.as_str() {
                "budget-proposal-coins" => self.open_coins(),
                "budget-proposal-transport" => self.open_config(creation),
                "budget-proposal-rpc-readonly" => {
                    self.open_config(creation);
                    self.step = Step::ReadOnlyRpc;
                }
                "budget-proposal-review" if self.preview.is_some() => self.step = Step::Review,
                "budget-proposal-sign" if self.preview.is_some() => self.step = Step::Sign,
                "budget-proposal-status"
                | "budget-proposal-unconfirmed"
                | "budget-proposal-conflict" => {
                    self.step = creation
                        .my_proposals
                        .first()
                        .map_or(Step::Mine, |own| Step::Status(own.hash.clone()));
                }
                "budget-proposal-mine" => self.step = Step::Mine,
                _ => {}
            }
        }
    }

    pub(super) fn take_votes(&mut self) -> bool {
        if self.step != Step::Votes {
            return false;
        }
        *self = Self::default();
        true
    }

    fn invalidate(&mut self) {
        self.pending = None;
        self.preview = None;
        self.reviewed_draft = None;
        self.transport = None;
        self.error = None;
        self.flow.forget();
    }

    fn replace_draft(&mut self, save: DraftSave) {
        let previous = self.pending.take();
        self.invalidate();
        self.save = save;
        if let Some(Pending::Preview { ask, .. } | Pending::Superseded(ask)) = previous {
            self.pending = Some(Pending::Superseded(ask));
        }
    }

    fn close_form(&mut self) {
        if matches!(self.save, DraftSave::Clean) && self.pending.is_none() {
            *self = Self::default();
        } else {
            self.save = DraftSave::Closing;
        }
    }

    fn stale(&mut self, issue: BudgetProposalError) {
        self.pending = None;
        self.reviewed_draft = None;
        self.flow.forget();
        if let Some(plan) = &mut self.preview {
            plan.ticket = None;
            plan.ready = false;
            self.step = Step::Stale;
        } else {
            self.step = Step::Form;
        }
        self.error = Some(issue);
    }

    fn open_coins(&mut self) {
        self.selection = match &self.edit.fields.coin_selection {
            ProposalCoinSelection::Manual { outpoints } => outpoints.clone(),
            ProposalCoinSelection::Auto => Vec::new(),
        };
        self.invalidate();
        self.step = Step::Coins;
    }

    fn open_config(&mut self, creation: &BudgetProposalCreation) {
        self.invalidate();
        self.rpc = rpc::Settings::from(&creation.submit);
        self.step = Step::Config;
    }

    fn request(&mut self, cx: &mut Ctx<'_>, purpose: Purpose) {
        let command = self.preview_command(&cx.snap.core_budget.proposal_creation.submit, purpose);
        cx.send(command);
    }

    fn preview_command(&mut self, submit: &BudgetProposalSubmitState, purpose: Purpose) -> Command {
        let mut draft = self.edit.fields.clone();
        if purpose == Purpose::Estimate {
            draft.coin_selection = ProposalCoinSelection::Manual {
                outpoints: self.selection.clone(),
            };
        }
        let ask = next_ask();
        self.invalidate();
        self.transport = Some(submit.clone());
        self.pending = Some(Pending::Preview {
            ask,
            draft: draft.clone(),
            purpose,
        });
        Command::BudgetProposalPreview { ask, draft }
    }

    pub(super) fn on_event(&mut self, event: &Event) {
        match event {
            Event::Snapshot(snap) => self.observe_draft(&snap.core_budget.proposal_creation, true),
            Event::Done {
                what: DoneWhat::BudgetProposalDraft,
                ask: None,
                result,
            } if matches!(self.pending, Some(Pending::Discard))
                && matches!(self.step, Step::Discard { .. }) =>
            {
                self.pending = None;
                match result {
                    Ok(()) => self.step = Step::Fresh,
                    Err(error) => self.error = Some(feedback::from_core(error)),
                }
            }
            Event::BudgetProposalPreviewed { ask, result } => {
                self.receive_preview(*ask, result);
            }
            Event::BudgetProposalRetried { ask, hash, result }
                if matches!(&self.pending, Some(Pending::Retry { ask: id, hash: target })
                    if id == ask && target == hash.as_str()) =>
            {
                self.pending = None;
                self.error = result.as_ref().err().map(feedback::from_core);
            }
            Event::BudgetProposalConfigSaved { ask, result } if matches!(self.pending, Some(Pending::SavingConfig { ask: id, .. }) if id == *ask) =>
            {
                let check = matches!(
                    self.pending.take(),
                    Some(Pending::SavingConfig { check: true, .. })
                );
                match result {
                    Ok(saved) => {
                        self.rpc = rpc::Settings::from(saved);
                        if check {
                            self.rpc.request_check();
                        } else {
                            self.step = Step::Form;
                        }
                    }
                    Err(error) => self.error = Some(feedback::from_core(error)),
                }
            }
            Event::BudgetProposalRpcChecked { ask, result } if matches!(self.pending, Some(Pending::CheckingRpc(id)) if id == *ask) =>
            {
                self.pending = None;
                match result {
                    Ok(checked) => self.rpc = rpc::Settings::from(checked),
                    Err(error) => self.error = Some(feedback::from_core(error)),
                }
            }
            Event::Done {
                what: DoneWhat::BudgetProposal,
                ask,
                result,
            } if self.step == Step::Sign && self.flow.on_done(*ask, result) => {
                self.finish_spend();
            }
            _ => {}
        }
    }

    fn receive_preview(&mut self, id: u64, result: &Result<BudgetProposalPreview, CoreError>) {
        if matches!(self.pending, Some(Pending::Superseded(ask)) if ask == id) {
            self.pending = None;
            return;
        }
        let Some(Pending::Preview {
            ask,
            draft,
            purpose,
        }) = &self.pending
        else {
            return;
        };
        if *ask != id {
            return;
        }
        let estimate = *purpose == Purpose::Estimate;
        match result {
            Ok(plan) if &plan.fields == draft && (estimate || self.edit.fields == *draft) => {
                if plan.ready && !review::valid(plan) {
                    self.error = Some(BudgetProposalError::Changed);
                } else if !estimate {
                    if matches!(self.save, DraftSave::Closing) {
                        *self = Self::default();
                        return;
                    }
                    self.save = DraftSave::Clean;
                    if *purpose == Purpose::Review && plan.ready {
                        self.step = Step::Review;
                    }
                }
                if *purpose != Purpose::BackgroundSave {
                    self.preview = Some(plan.clone());
                }
            }
            Ok(_) => self.error = Some(BudgetProposalError::Changed),
            Err(error) => self.error = Some(feedback::from_core(error)),
        }
        if !estimate && self.error.is_some() {
            self.save = DraftSave::Failed;
        }
        self.pending = (self.step == Step::Review).then_some(Pending::ReviewedSnapshot);
    }

    // A reply may be delivered one frame before its snapshot. Only the matching
    // snapshot can authorize the password screen. Later revocations are final.
    fn observe_draft(&mut self, creation: &BudgetProposalCreation, new_snapshot: bool) {
        if !matches!(self.step, Step::Review | Step::Sign) || self.flow.waiting() {
            return;
        }
        let current = self.matching_draft(creation);
        if matches!(self.pending, Some(Pending::ReviewedSnapshot)) {
            if let Some(id) = current {
                self.reviewed_draft = Some(id.to_owned());
                self.pending = None;
                return;
            }
            if !new_snapshot {
                return;
            }
        }
        if current.is_none() || current != self.reviewed_draft.as_deref() {
            self.stale(BudgetProposalError::Changed);
        }
    }

    fn matching_draft<'a>(&self, creation: &'a BudgetProposalCreation) -> Option<&'a str> {
        let local = self.preview.as_ref()?;
        let draft = creation.draft.as_ref()?;
        (!draft.draft_id.is_empty()
            && local.ready
            && local.ticket.is_some()
            && draft.fields == local.fields
            && draft.preview_state.as_ref() == Some(local))
        .then_some(draft.draft_id.as_str())
    }

    fn finish_spend(&mut self) {
        let Some((hash, result)) = self.flow.take_result() else {
            // The shared password gate retains its pause and retry state.
            return;
        };
        if let Err(CoreError::BudgetProposal(
            issue @ (BudgetProposalError::Changed
            | BudgetProposalError::FeeChanged
            | BudgetProposalError::PlanExpired
            | BudgetProposalError::FirstPaymentDeadline
            | BudgetProposalError::SelectedCoinUnavailable
            | BudgetProposalError::NoFunds { .. }),
        )) = &result
        {
            self.stale(issue.clone());
            return;
        }
        self.invalidate();
        match result {
            Ok(()) => self.step = Step::Status(hash),
            Err(error) => {
                let issue = feedback::from_core(&error);
                self.step = match issue {
                    BudgetProposalError::BroadcastUnknown
                    | BudgetProposalError::BroadcastRejected
                    | BudgetProposalError::InFlight
                    | BudgetProposalError::NotConfirmed
                    | BudgetProposalError::ReconciliationConflict
                    | BudgetProposalError::FeeFailed
                    | BudgetProposalError::Storage => Step::Status(hash),
                    _ => Step::Form,
                };
                self.error = Some(issue);
            }
        }
    }

    fn operation(&self, snap: &Snapshot) -> Option<Spend> {
        let creation = &snap.core_budget.proposal_creation;
        let plan = self.preview.as_ref()?;
        if !allowed(snap)
            || snap.core_budget.offline
            || self.pending.is_some()
            || self.matching_draft(creation)? != self.reviewed_draft.as_deref()?
            || self.transport.as_ref() != Some(&creation.submit)
            || !review::valid(plan)
            || plan.fields != self.edit.fields
            || creation.my_proposals.iter().any(|own| {
                plan.object_hash
                    .as_ref()
                    .is_some_and(|hash| own.hash.eq_ignore_ascii_case(hash))
            })
            || !creation
                .superblocks
                .iter()
                .any(|b| b.height == plan.fields.first_superblock_height)
            || !plan.inputs.iter().all(|coin| {
                creation.eligible_coins.iter().any(|available| {
                    available.outpoint == coin.outpoint
                        && available.amount == coin.amount
                        && available.address == coin.address
                })
            })
        {
            return None;
        }
        let operation = Spend::CreateBudgetProposal {
            draft: plan.fields.clone(),
            ticket: plan.ticket.clone()?.into(),
        };
        let debit = plan.collateral_fee.checked_add(plan.network_fee?)?;
        (evolite_api::confirm::outgoing(&operation, &snap.wallet.as_ref()?.fees) == Some(debit))
            .then_some(operation)
    }

    pub(super) fn show(&mut self, ui: &mut Ui, a: &mut Assets, cx: &mut Ctx<'_>) -> bool {
        if self.step == Step::Closed {
            return false;
        }
        let creation = &cx.snap.core_budget.proposal_creation;
        if self.step == Step::Open {
            self.initialize(creation);
        } else if self.step == Step::Fresh {
            *self = Self {
                step: Step::Form,
                edit: editor::Edit::fresh(creation),
                ..Self::default()
            };
        }
        if !allowed(cx.snap) && !matches!(self.step, Step::Mine | Step::Status(_)) {
            self.invalidate();
            self.rpc = rpc::Settings::default();
            self.step = Step::Open;
            self.gate(ui, a, cx);
            return true;
        }
        self.observe_draft(creation, false);
        if matches!(self.step, Step::Review | Step::Sign)
            && !matches!(self.pending, Some(Pending::ReviewedSnapshot))
            && !self.flow.waiting()
            && self.operation(cx.snap).is_none()
        {
            self.stale(BudgetProposalError::Changed);
        }
        match &self.step {
            Step::Form => self.form(ui, a, cx),
            Step::Discard { .. } => self.discard(ui, a, cx),
            Step::Coins => self.coins(ui, a, cx),
            Step::Config => self.config(ui, a, cx),
            #[cfg(feature = "dev-tools")]
            Step::ReadOnlyRpc => self.read_only_rpc(ui, a, cx),
            Step::Review | Step::Stale => self.review(ui, a, cx),
            Step::Sign => self.sign(ui, a, cx),
            Step::Mine => self.mine(ui, a, cx),
            Step::Status(hash) | Step::NewDeposit(hash) => {
                let own = creation.my_proposals.iter().find(|own| own.hash == *hash);
                self.status(ui, a, cx, own);
            }
            Step::Open | Step::Fresh | Step::Closed | Step::Votes => {}
        }
        true
    }
}

fn allowed(snap: &Snapshot) -> bool {
    let c = &snap.core_budget.proposal_creation;
    (snap.network == Network::Testnet || crate::is_demo(snap))
        && snap.wallet.is_some()
        && c.enabled
        && c.disabled_reason.is_none()
}

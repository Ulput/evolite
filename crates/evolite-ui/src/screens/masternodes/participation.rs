//! Shared-masternode participation, dev-tools preview only: the coordinator's proposal (N1),
//! the consent and funding signatures (N2), the reward address change (N3) and the standby
//! exit file (N4).
//!
//! Everything here is the mockup's example. The demo core keeps answering the N1-N4 commands
//! with `NotAvailable`, so this flow never sends a command, never opens a file dialog and never
//! signs anything: its transitions are local preview steps under a constant example banner.

use crate::components::{
    Assets, ButtonKind, FieldKind, button, button_enabled, button_row, card, danger_warning,
    divider, field_label, full_id, info_notice, kv_row_fit, kv_row_fit_in, notice,
    notice_with_action, page_header, para, text_action, text_field, text_field_secret, word_chip,
};
use crate::context::Ctx;
use crate::screens::send::core_address::{CoreAddress, check};
use crate::secret::Secret;
use crate::theme::{Palette, Weight, mono, sans};
use egui::{Margin, Ui};
use evolite_api::{
    ForkState, Masternode, MasternodeKind, MasternodeShare, MasternodeStatus, Network,
    SharedProposalReview, SharedProposalStage,
};
use std::time::{Duration, Instant};

/// The fixed fee of the unilateral exit: the standby pair pays the same 1 000 duffs.
const STANDBY_FEE: u64 = 1000;
/// How long a preview "waiting" step stays before it shows its prepared outcome.
const WAIT: Duration = Duration::from_millis(350);
/// What is unknown in a row: an em dash, never 0 or empty.
const UNKNOWN: &str = "\u{2014}";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Msg {
    WrongPassword,
    Changed,
    FeeChanged,
    #[allow(
        dead_code,
        reason = "cataloged error for the core's missing-coin refusal; no preview state triggers it"
    )]
    CoinMissing,
    ProposalRead,
    FileSave,
    NotCover,
}

fn msg_text(m: Msg) -> &'static str {
    match m {
        Msg::WrongPassword => tr!("Wrong password"),
        Msg::Changed => tr!("The shared proposal has changed. Open the new copy."),
        Msg::FeeChanged => tr!("The shared proposal's fee has changed. Open the new copy."),
        Msg::CoinMissing => tr!("A contribution coin is not available in this wallet."),
        Msg::ProposalRead => {
            tr!("The proposal file could not be read. Check the file and choose it again.")
        }
        Msg::FileSave => {
            tr!(
                "The file could not be saved. Choose another folder or enter the password and try again."
            )
        }
        Msg::NotCover => tr!("The share amount does not cover the penalty and the fee."),
    }
}

fn is_blocking(msg: Msg) -> bool {
    matches!(msg, Msg::Changed | Msg::FeeChanged | Msg::CoinMissing)
}

/// A waiting line: the spinner and its words, and one focusable reading stop so Tab never
/// lands on nothing while the preview waits; it takes no click and runs no command.
fn wait_row(ui: &mut Ui, p: &Palette, text: &str) {
    let row = ui.horizontal(|ui| {
        ui.spinner();
        ui.add(para(text, 14., Weight::Regular, p.text));
    });
    let rect = row.response.rect;
    let resp = ui.interact(
        rect,
        ui.id().with(("participation-wait", text)),
        egui::Sense::focusable_noninteractive(),
    );
    crate::components::named(&resp, egui::WidgetType::Label, true, text);
    let name = crate::i18n::spoken(text);
    ui.ctx().accesskit_node_builder(resp.id, |node| {
        node.set_label(name.clone());
    });
    if resp.has_focus() {
        ui.painter().rect_stroke(
            rect.expand(4.0),
            egui::CornerRadius::same(8),
            egui::Stroke::new(1.0, p.accent),
            egui::StrokeKind::Inside,
        );
    }
}

#[derive(Default, Clone, Copy, PartialEq, Eq, Debug)]
enum ShareVariant {
    #[default]
    Normal,
    AfterEarly,
    ZeroPenalty,
    NotCover,
}

#[derive(Default, Clone, Copy, PartialEq, Eq, Debug)]
enum View {
    #[default]
    Closed,
    ProposalEmpty,
    ProposalLoading,
    Proposal,
    ProposalError,
    Consent,
    ConsentWaiting,
    ConsentSaved,
    Funding,
    FundingWaiting,
    FundingSaved,
    Tools,
    RewardInput,
    RewardReview,
    RewardPassword,
    RewardWaiting,
    RewardSaved,
    StandbyReview,
    StandbyPassword,
    StandbyWaiting,
    StandbySaved,
}

#[derive(Default)]
pub struct Flow {
    view: View,
    review: Option<SharedProposalReview>,
    /// The wallet's shared node: service, ProTxHash and the share's place.
    node: String,
    service: String,
    share_index: u16,
    share_variant: ShareVariant,
    reward_address: String,
    password: Secret<String>,
    error: Option<Msg>,
    /// A blocking change stays set when a step goes back, until another file is loaded.
    stale: Option<Msg>,
    show_details: bool,
    /// A preset that shows the bottom of a long scrolling review.
    scroll_to_end: bool,
    focus_password: bool,
    destination: Option<String>,
    /// When set, a preview waiting/loading step advances after [`WAIT`].
    auto_started: Option<Instant>,
    pending: Option<crate::presets::Open>,
}

impl Flow {
    fn close(&mut self) {
        *self = Self::default();
    }

    fn clear_password(&mut self) {
        self.password.forget();
        self.focus_password = false;
    }

    /// The header's "Open proposal": the empty proposal step.
    pub(super) fn begin_proposal(&mut self) {
        *self = Self {
            view: View::ProposalEmpty,
            ..Default::default()
        };
    }

    /// Escape: the same safe step back as its «Back» button; waiting steps stay put.
    fn escape(&mut self) {
        match self.view {
            View::ProposalEmpty
            | View::Proposal
            | View::ProposalError
            | View::Tools
            | View::ConsentSaved
            | View::FundingSaved
            | View::RewardSaved
            | View::StandbySaved => self.close(),
            View::Consent | View::Funding => {
                self.return_to_proposal();
            }
            View::RewardInput | View::StandbyReview => {
                self.view = View::Tools;
                self.error = None;
            }
            View::RewardReview => {
                self.view = View::RewardInput;
                self.error = None;
            }
            View::RewardPassword => {
                self.view = View::RewardReview;
                self.error = None;
                self.clear_password();
            }
            View::StandbyPassword => {
                self.view = View::StandbyReview;
                self.error = None;
                self.clear_password();
            }
            View::ProposalLoading
            | View::ConsentWaiting
            | View::FundingWaiting
            | View::RewardWaiting
            | View::StandbyWaiting
            | View::Closed => {}
        }
    }

    /// The shared node card's "Manage share": the share tools.
    pub(super) fn begin_tools(&mut self, node: String, index: u16, service: String) {
        *self = Self {
            view: View::Tools,
            review: Some(evolite_core::scenario::shared_proposal_review(
                SharedProposalStage::Frozen,
            )),
            node,
            share_index: index,
            service,
            ..Default::default()
        };
    }

    /// «Back» / Escape from a signing step: a blocking change stays marked until a new file.
    fn return_to_proposal(&mut self) {
        if self.stale.is_none()
            && let Some(error) = self.error
            && is_blocking(error)
        {
            self.stale = Some(error);
        }
        self.view = View::Proposal;
        self.error = None;
        self.show_details = false;
        self.clear_password();
    }

    /// The blocking change shown on a proposal or a signing step, if any.
    fn blocked(&self) -> Option<Msg> {
        self.stale
            .or_else(|| self.error.filter(|error| is_blocking(*error)))
    }

    /// Starts the preview check of the demo session file.
    fn start_loading(&mut self) {
        self.view = View::ProposalLoading;
        self.review = None;
        self.error = None;
        self.stale = None;
        self.show_details = false;
        self.scroll_to_end = false;
        self.destination = Some("shared-proposal.json".into());
        self.auto_started = Some(Instant::now());
        self.clear_password();
    }

    fn start_waiting(&mut self, view: View, name: &str) {
        self.view = view;
        self.error = None;
        self.show_details = false;
        self.destination = Some(name.into());
        self.auto_started = Some(Instant::now());
        self.clear_password();
    }

    fn advance(&mut self, ctx: &egui::Context) {
        let Some(started) = self.auto_started else {
            return;
        };
        let elapsed = started.elapsed();
        if elapsed < WAIT {
            ctx.request_repaint_after(WAIT - elapsed);
            return;
        }
        self.auto_started = None;
        match self.view {
            View::ProposalLoading => {
                if self.review.is_none() {
                    self.review = Some(evolite_core::scenario::shared_proposal_review(
                        SharedProposalStage::Frozen,
                    ));
                }
                self.view = View::Proposal;
                self.destination = None;
            }
            View::ConsentWaiting => self.view = View::ConsentSaved,
            View::FundingWaiting => self.view = View::FundingSaved,
            View::RewardWaiting => self.view = View::RewardSaved,
            View::StandbyWaiting => self.view = View::StandbySaved,
            _ => {}
        }
    }

    /// The demo password: "wrong" shows the wrong-password preview, any other text goes on.
    fn takes_password(&mut self, waiting: View, name: &str) -> bool {
        if self.password.is_empty() {
            return false;
        }
        let wrong = self.password.expose(|s| s.trim() == "wrong");
        self.clear_password();
        if wrong {
            self.error = Some(Msg::WrongPassword);
            self.focus_password = true;
            return false;
        }
        self.start_waiting(waiting, name);
        true
    }

    /// The preset this launch asks for, when it is one of the participation views.
    pub(crate) fn set_preset(&mut self, open: Option<crate::presets::Open>) {
        if let Some(open) = open
            && matches!(
                open,
                crate::presets::Open::SharedProposalOpenEmpty
                    | crate::presets::Open::SharedProposalOpenLoading
                    | crate::presets::Open::SharedProposalDraft
                    | crate::presets::Open::SharedProposalFrozen
                    | crate::presets::Open::SharedProposalSigned
                    | crate::presets::Open::SharedProposalCombined
                    | crate::presets::Open::SharedProposalComplete
                    | crate::presets::Open::SharedProposalBroadcast
                    | crate::presets::Open::SharedProposalStranger
                    | crate::presets::Open::SharedProposalEdited
                    | crate::presets::Open::SharedProposalZeroPenalty
                    | crate::presets::Open::SharedProposalError
                    | crate::presets::Open::SharedProposalStale
                    | crate::presets::Open::SharedProposalFeeStale
                    | crate::presets::Open::SharedProposalFrozenHidden
                    | crate::presets::Open::SharedProposalConsentPassword
                    | crate::presets::Open::SharedProposalConsentWaiting
                    | crate::presets::Open::SharedProposalConsentSaved
                    | crate::presets::Open::SharedProposalConsentWrongPassword
                    | crate::presets::Open::SharedProposalConsentChanged
                    | crate::presets::Open::SharedProposalConsentZeroPenalty
                    | crate::presets::Open::SharedProposalFundingPassword
                    | crate::presets::Open::SharedProposalFundingWaiting
                    | crate::presets::Open::SharedProposalFundingSaved
                    | crate::presets::Open::SharedProposalFundingError
                    | crate::presets::Open::SharedProposalFundingZeroPenalty
                    | crate::presets::Open::SharedProposalFundingWrongPassword
                    | crate::presets::Open::SharedTools
                    | crate::presets::Open::SharedRewardInput
                    | crate::presets::Open::SharedRewardInvalid
                    | crate::presets::Open::SharedRewardCurrent
                    | crate::presets::Open::SharedRewardVoting
                    | crate::presets::Open::SharedRewardReview
                    | crate::presets::Open::SharedRewardPassword
                    | crate::presets::Open::SharedRewardWaiting
                    | crate::presets::Open::SharedRewardSaved
                    | crate::presets::Open::SharedRewardWrongPassword
                    | crate::presets::Open::SharedRewardError
                    | crate::presets::Open::SharedStandbyReview
                    | crate::presets::Open::SharedStandbyReviewHidden
                    | crate::presets::Open::SharedStandbyReviewBottom
                    | crate::presets::Open::SharedStandbyAfterEarly
                    | crate::presets::Open::SharedStandbyZeroPenalty
                    | crate::presets::Open::SharedStandbyNotCover
                    | crate::presets::Open::SharedStandbyPassword
                    | crate::presets::Open::SharedStandbyWaiting
                    | crate::presets::Open::SharedStandbySaved
                    | crate::presets::Open::SharedStandbyWrongPassword
                    | crate::presets::Open::SharedStandbyError
            )
        {
            self.pending = Some(open);
        }
    }

    fn apply_preset(&mut self, cx: &Ctx) {
        use crate::presets::Open;
        let Some(open) = self.pending.take() else {
            return;
        };
        *self = Self::default();
        if let Some(node) = cx
            .snap
            .wallet
            .as_ref()
            .and_then(|w| w.masternodes.iter().find(|n| n.share.is_some()))
        {
            self.node = node.pro_tx.clone();
            self.service = node.service.clone().unwrap_or_else(|| node.pro_tx.clone());
            self.share_index = node.share.as_ref().map_or(0, |share| share.index);
        }
        let review = |stage| evolite_core::scenario::shared_proposal_review(stage);
        let new_reward = || evolite_core::scenario::SHARED_NEW_REWARD_ADDRESS.to_owned();
        match open {
            Open::SharedProposalOpenEmpty => {
                self.view = View::ProposalEmpty;
            }
            Open::SharedProposalOpenLoading => {
                self.view = View::ProposalLoading;
                self.destination = Some("shared-proposal.json".into());
            }
            Open::SharedProposalDraft => {
                self.view = View::Proposal;
                self.review = Some(review(SharedProposalStage::Draft));
            }
            Open::SharedProposalFrozen | Open::SharedProposalFrozenHidden => {
                self.view = View::Proposal;
                self.review = Some(review(SharedProposalStage::Frozen));
            }
            Open::SharedProposalStale => {
                self.view = View::Proposal;
                self.review = Some(review(SharedProposalStage::Frozen));
                self.stale = Some(Msg::Changed);
            }
            Open::SharedProposalFeeStale => {
                self.view = View::Proposal;
                self.review = Some(review(SharedProposalStage::Frozen));
                self.stale = Some(Msg::FeeChanged);
            }
            Open::SharedProposalSigned => {
                let mut r = review(SharedProposalStage::Signing);
                r.signed_shares = vec![0];
                self.view = View::Proposal;
                self.review = Some(r);
            }
            Open::SharedProposalCombined => {
                self.view = View::Proposal;
                self.review = Some(review(SharedProposalStage::Combined));
            }
            Open::SharedProposalComplete => {
                self.view = View::Proposal;
                self.review = Some(review(SharedProposalStage::FundingSigned));
            }
            Open::SharedProposalBroadcast => {
                self.view = View::Proposal;
                self.review = Some(review(SharedProposalStage::Broadcast));
            }
            Open::SharedProposalStranger => {
                let mut r = review(SharedProposalStage::Frozen);
                r.own_share_index = None;
                self.view = View::Proposal;
                self.review = Some(r);
            }
            Open::SharedProposalEdited => {
                let mut r = review(SharedProposalStage::Frozen);
                r.edited = true;
                self.view = View::Proposal;
                self.review = Some(r);
            }
            Open::SharedProposalZeroPenalty => {
                let mut r = review(SharedProposalStage::Frozen);
                r.terms.early_penalty = 0;
                self.view = View::Proposal;
                self.review = Some(r);
            }
            Open::SharedProposalError => {
                self.view = View::ProposalError;
                self.destination = Some("shared-proposal.json".into());
                self.error = Some(Msg::ProposalRead);
            }
            Open::SharedProposalConsentPassword => {
                self.view = View::Consent;
                self.review = Some(review(SharedProposalStage::Frozen));
            }
            Open::SharedProposalConsentWaiting => {
                self.view = View::ConsentWaiting;
                self.review = Some(review(SharedProposalStage::Frozen));
                self.destination = Some("shared-proposal-consent-signed.json".into());
            }
            Open::SharedProposalConsentSaved => {
                self.view = View::ConsentSaved;
                self.review = Some(review(SharedProposalStage::Frozen));
                self.destination = Some("shared-proposal-consent-signed.json".into());
            }
            Open::SharedProposalConsentWrongPassword => {
                self.view = View::Consent;
                self.review = Some(review(SharedProposalStage::Frozen));
                self.error = Some(Msg::WrongPassword);
                self.focus_password = true;
            }
            Open::SharedProposalConsentChanged => {
                self.view = View::Consent;
                self.review = Some(review(SharedProposalStage::Frozen));
                self.error = Some(Msg::Changed);
            }
            Open::SharedProposalConsentZeroPenalty => {
                let mut r = review(SharedProposalStage::Frozen);
                r.terms.early_penalty = 0;
                self.view = View::Consent;
                self.review = Some(r);
            }
            Open::SharedProposalFundingPassword => {
                self.view = View::Funding;
                self.review = Some(review(SharedProposalStage::Combined));
            }
            Open::SharedProposalFundingWaiting => {
                self.view = View::FundingWaiting;
                self.review = Some(review(SharedProposalStage::Combined));
                self.destination = Some("shared-proposal-funding-signed.json".into());
            }
            Open::SharedProposalFundingSaved => {
                self.view = View::FundingSaved;
                self.review = Some(review(SharedProposalStage::Combined));
                self.destination = Some("shared-proposal-funding-signed.json".into());
            }
            Open::SharedProposalFundingError => {
                self.view = View::Funding;
                self.review = Some(review(SharedProposalStage::Combined));
                self.error = Some(Msg::FeeChanged);
            }
            Open::SharedProposalFundingZeroPenalty => {
                let mut r = review(SharedProposalStage::Combined);
                r.terms.early_penalty = 0;
                self.view = View::Funding;
                self.review = Some(r);
            }
            Open::SharedProposalFundingWrongPassword => {
                self.view = View::Funding;
                self.review = Some(review(SharedProposalStage::Combined));
                self.error = Some(Msg::WrongPassword);
                self.focus_password = true;
            }
            Open::SharedTools => {
                self.view = View::Tools;
                self.review = Some(review(SharedProposalStage::Frozen));
            }
            Open::SharedRewardInput => {
                self.view = View::RewardInput;
                self.review = Some(review(SharedProposalStage::Frozen));
            }
            Open::SharedRewardInvalid => {
                self.view = View::RewardInput;
                self.reward_address = "not-a-dash-address".into();
                self.review = Some(review(SharedProposalStage::Frozen));
            }
            Open::SharedRewardCurrent => {
                self.view = View::RewardInput;
                self.reward_address = evolite_core::scenario::SHARED_REFUND_ADDRESS.into();
                self.review = Some(review(SharedProposalStage::Frozen));
            }
            Open::SharedRewardVoting => {
                self.view = View::RewardInput;
                self.reward_address = evolite_core::scenario::SHARED_VOTING_ADDRESS.into();
                self.review = Some(review(SharedProposalStage::Frozen));
            }
            Open::SharedRewardReview => {
                self.view = View::RewardReview;
                self.reward_address = new_reward();
                self.review = Some(review(SharedProposalStage::Frozen));
            }
            Open::SharedRewardPassword => {
                self.view = View::RewardPassword;
                self.reward_address = new_reward();
                self.review = Some(review(SharedProposalStage::Frozen));
            }
            Open::SharedRewardWaiting => {
                self.view = View::RewardWaiting;
                self.reward_address = new_reward();
                self.destination = Some("reward-update.hex".into());
                self.review = Some(review(SharedProposalStage::Frozen));
            }
            Open::SharedRewardSaved => {
                self.view = View::RewardSaved;
                self.reward_address = new_reward();
                self.destination = Some("reward-update.hex".into());
                self.review = Some(review(SharedProposalStage::Frozen));
            }
            Open::SharedRewardWrongPassword => {
                self.view = View::RewardPassword;
                self.reward_address = new_reward();
                self.error = Some(Msg::WrongPassword);
                self.review = Some(review(SharedProposalStage::Frozen));
                self.focus_password = true;
                self.scroll_to_end = true;
            }
            Open::SharedRewardError => {
                self.view = View::RewardPassword;
                self.reward_address = new_reward();
                self.error = Some(Msg::FileSave);
                self.review = Some(review(SharedProposalStage::Frozen));
                self.scroll_to_end = true;
            }
            Open::SharedStandbyReview | Open::SharedStandbyReviewHidden => {
                self.view = View::StandbyReview;
                self.review = Some(review(SharedProposalStage::Frozen));
            }
            Open::SharedStandbyReviewBottom => {
                self.view = View::StandbyReview;
                self.scroll_to_end = true;
                self.review = Some(review(SharedProposalStage::Frozen));
            }
            Open::SharedStandbyAfterEarly => {
                self.view = View::StandbyReview;
                self.share_variant = ShareVariant::AfterEarly;
                self.review = Some(review(SharedProposalStage::Frozen));
            }
            Open::SharedStandbyZeroPenalty => {
                self.view = View::StandbyReview;
                self.share_variant = ShareVariant::ZeroPenalty;
                self.review = Some(review(SharedProposalStage::Frozen));
            }
            Open::SharedStandbyNotCover => {
                self.view = View::StandbyReview;
                self.share_variant = ShareVariant::NotCover;
                self.review = Some(review(SharedProposalStage::Frozen));
            }
            Open::SharedStandbyPassword => {
                self.view = View::StandbyPassword;
                self.review = Some(review(SharedProposalStage::Frozen));
            }
            Open::SharedStandbyWaiting => {
                self.view = View::StandbyWaiting;
                self.destination = Some("standby-dissolution.txt".into());
                self.review = Some(review(SharedProposalStage::Frozen));
            }
            Open::SharedStandbySaved => {
                self.view = View::StandbySaved;
                self.destination = Some("standby-dissolution.txt".into());
                self.review = Some(review(SharedProposalStage::Frozen));
            }
            Open::SharedStandbyWrongPassword => {
                self.view = View::StandbyPassword;
                self.error = Some(Msg::WrongPassword);
                self.review = Some(review(SharedProposalStage::Frozen));
                self.focus_password = true;
                self.scroll_to_end = true;
            }
            Open::SharedStandbyError => {
                self.view = View::StandbyPassword;
                self.error = Some(Msg::FileSave);
                self.review = Some(review(SharedProposalStage::Frozen));
                self.scroll_to_end = true;
            }
            _ => {}
        }
    }

    /// Draws the flow when one is open. False when the list should show instead.
    pub(super) fn show(&mut self, ui: &mut Ui, a: &mut Assets, cx: &mut Ctx) -> bool {
        self.apply_preset(cx);
        self.advance(ui.ctx());
        if self.view == View::Closed {
            return false;
        }
        if cx.network() != Network::Testnet || cx.snap.core_v24 != ForkState::Active {
            self.close();
            return false;
        }
        if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            self.escape();
            if self.view == View::Closed {
                return false;
            }
        }
        let share = self.share(cx);
        let needs_share = !matches!(
            self.view,
            View::ProposalEmpty
                | View::ProposalLoading
                | View::Proposal
                | View::ProposalError
                | View::Consent
                | View::ConsentWaiting
                | View::ConsentSaved
                | View::Funding
                | View::FundingWaiting
                | View::FundingSaved
        );
        if needs_share && share.is_none() {
            self.close();
            return false;
        }
        let title = self.title();
        let crumb = crate::i18n::own(&format!(
            "{}  ›  {}  ›  {}",
            crate::i18n::spoken(tr!("Masternodes")),
            crate::i18n::spoken(tr!("Shared masternode")),
            crate::i18n::spoken(title)
        ));
        ui.label(crumb);
        page_header(ui, a, tr!("Shared masternode"), None, |_, _| {});
        info_notice(
            ui,
            a,
            tr!("This is the mockup's example: nothing is signed, saved or sent to the network."),
        );
        ui.add_space(8.0);
        let p = a.p;
        let scroll_to_end = self.scroll_to_end;
        let mut scroll = egui::ScrollArea::vertical();
        if scroll_to_end {
            scroll = scroll.stick_to_bottom(true);
        }
        scroll.show(ui, |ui| {
            card(&p, Margin::same(20)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                self.draw_card(ui, a, cx, share.as_ref());
            });
        });
        true
    }

    fn share(&self, cx: &Ctx) -> Option<MasternodeShare> {
        let wallet = cx.snap.wallet.as_ref()?;
        let node = wallet
            .masternodes
            .iter()
            .find(|node| node.pro_tx == self.node)?;
        if !eligible_node(node) {
            return None;
        }
        let mut share = node
            .share
            .clone()
            .filter(|share| share.index == self.share_index && share.mine > 0)?;
        if !share
            .refund_address
            .as_deref()
            .is_some_and(|address| !address.trim().is_empty())
        {
            return None;
        }
        match self.share_variant {
            ShareVariant::Normal => {}
            // The early period is already over: its end block is below the chain tip.
            ShareVariant::AfterEarly => {
                share.early_until = Some(cx.snap.sync.tip_height.saturating_sub(100));
            }
            ShareVariant::ZeroPenalty => share.penalty = 0,
            ShareVariant::NotCover => {
                // A small share whose penalty and fee do not fit: the full variant alone would
                // leave the fee uncovered, so neither variant can be offered.
                share.mine = 500_000_000;
                share.total = 500_000_000;
                share.penalty = 500_000_000;
                share.of = 1;
            }
        }
        Some(share)
    }

    fn title(&self) -> &'static str {
        match self.view {
            View::ProposalEmpty | View::ProposalLoading | View::Proposal | View::ProposalError => {
                tr!("Proposal conditions")
            }
            View::Consent | View::ConsentWaiting => tr!("Sign consent"),
            View::ConsentSaved => tr!("Consent signed"),
            View::Funding | View::FundingWaiting => tr!("Sign funding"),
            View::FundingSaved => tr!("Funding signature added"),
            View::Tools => tr!("Your share"),
            View::RewardInput | View::RewardReview | View::RewardPassword | View::RewardWaiting => {
                tr!("Change reward address")
            }
            View::RewardSaved => tr!("Signed file saved"),
            View::StandbyReview | View::StandbyPassword | View::StandbyWaiting => {
                tr!("Prepare standby exit")
            }
            View::StandbySaved => tr!("Standby file saved"),
            View::Closed => "",
        }
    }

    fn draw_card(
        &mut self,
        ui: &mut Ui,
        a: &mut Assets,
        cx: &mut Ctx,
        share: Option<&MasternodeShare>,
    ) {
        let p = a.p;
        let compact = matches!(
            self.view,
            View::Consent | View::ConsentWaiting | View::Funding | View::FundingWaiting
        );
        let signing = matches!(self.view, View::Consent | View::Funding);
        let mut toggle_details = false;
        ui.horizontal(|ui| {
            ui.add(para(self.title(), 19., Weight::SemiBold, p.text));
            word_chip(ui, &p, tr!("Testnet"), p.accent, true);
            if signing {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let (icon, label) = if self.show_details {
                        ("chevron-right", tr!("Hide details"))
                    } else {
                        ("chevron-down", tr!("Details"))
                    };
                    if text_action(ui, a, icon, label).clicked() {
                        toggle_details = true;
                    }
                });
            }
        });
        if toggle_details {
            self.show_details = !self.show_details;
        }
        ui.add_space(if compact { 8. } else { 12. });
        self.draw_step(ui, a, cx, share);
        // Views with a field show their own error next to it; the others show it here.
        let local_error = matches!(
            self.view,
            View::ProposalError
                | View::Consent
                | View::Funding
                | View::RewardInput
                | View::RewardPassword
                | View::StandbyPassword
        );
        if !local_error && let Some(error) = self.error {
            ui.add_space(8.);
            crate::components::error_notice(ui, a, msg_text(error), None);
        }
        let gap = if compact { 8. } else { 12. };
        ui.add_space(gap);
        divider(ui, &p);
        self.draw_buttons(ui, a, cx, share);
    }

    fn draw_step(
        &mut self,
        ui: &mut Ui,
        a: &mut Assets,
        cx: &mut Ctx,
        share: Option<&MasternodeShare>,
    ) {
        let p = a.p;
        match self.view {
            View::ProposalEmpty => {
                ui.add(para(
                    tr!("The coordinator sent a proposal file (.json, testnet). Choose it to read the conditions."),
                    14.,
                    Weight::Regular,
                    p.text,
                ));
            }
            View::ProposalLoading => {
                if let Some(name) = &self.destination {
                    ui.label(crate::i18n::own(name));
                }
                ui.add_space(8.);
                wait_row(ui, &p, tr!("Checking the proposal…"));
            }
            View::ProposalError => {
                if let Some(name) = &self.destination {
                    ui.label(crate::i18n::own(name));
                    ui.add_space(8.);
                }
                if let Some(error) = self.error {
                    crate::components::error_notice(ui, a, msg_text(error), None);
                }
            }
            View::Proposal => self.draw_proposal(ui, a),
            View::Consent => self.draw_consent(ui, a),
            View::ConsentWaiting => self.draw_signing_waiting(ui, a, false),
            View::ConsentSaved => {
                ui.add(para(
                    tr!("The consent is signed. The file is updated on this computer. Send the file back to the coordinator. Nothing was sent to the network."),
                    14.,
                    Weight::Regular,
                    p.text,
                ));
                if let Some(name) = &self.destination {
                    ui.add_space(8.);
                    ui.label(crate::i18n::own(name));
                }
            }
            View::Funding => self.draw_funding(ui, a),
            View::FundingWaiting => self.draw_signing_waiting(ui, a, true),
            View::FundingSaved => {
                ui.add(para(
                    tr!("The funding signature is added. The file is updated on this computer. Send the file back to the coordinator. Nothing was sent to the network."),
                    14.,
                    Weight::Regular,
                    p.text,
                ));
                if let Some(name) = &self.destination {
                    ui.add_space(8.);
                    ui.label(crate::i18n::own(name));
                }
            }
            View::Tools => self.draw_tools(ui, a, share),
            View::RewardInput => self.draw_reward_input(ui, a, share),
            View::RewardReview => self.draw_reward_review(ui, a, share),
            View::RewardPassword => self.draw_reward_password(ui, a, share),
            View::RewardWaiting => {
                if let Some(share) = share {
                    self.draw_share_heading(ui, a, share);
                    kv_row_fit(
                        ui,
                        &p,
                        tr!("New reward address"),
                        &crate::i18n::own(self.reward_address.trim()),
                        mono(12., Weight::Medium),
                    );
                    ui.add_space(8.);
                    wait_row(ui, &p, tr!("Preparing the update…"));
                }
            }
            View::RewardSaved => {
                self.draw_reward_saved(ui, a, share);
            }
            View::StandbyReview => self.draw_standby_review(ui, a, cx, share),
            View::StandbyPassword => self.draw_standby_password(ui, a, cx, share),
            View::StandbyWaiting => {
                self.draw_standby_summary(ui, a, cx, share);
                ui.add_space(8.);
                self.draw_standby_warning(ui, a);
                ui.add_space(8.);
                wait_row(ui, &p, tr!("Preparing the standby exit…"));
            }
            View::StandbySaved => {
                self.draw_standby_saved(ui, a);
            }
            View::Closed => {}
        }
    }

    fn draw_identity(&self, ui: &mut Ui, a: &mut Assets, review: &SharedProposalReview) {
        let p = a.p;
        kv_row_fit(
            ui,
            &p,
            tr!("Session"),
            &crate::i18n::own(&review.session_code),
            mono(13., Weight::Medium),
        );
        full_row(ui, a, tr!("Session ID"), &review.session_id);
        kv_row_fit(
            ui,
            &p,
            tr!("Revision"),
            &review.revision.to_string(),
            mono(13., Weight::Medium),
        );
        kv_row_fit(
            ui,
            &p,
            tr!("Fingerprint"),
            &crate::i18n::own(&review.fingerprint),
            mono(13., Weight::Medium),
        );
        let network = if review.network.eq_ignore_ascii_case("testnet") {
            tr!("Testnet").to_owned()
        } else {
            crate::i18n::own(&review.network)
        };
        kv_row_fit(ui, &p, tr!("Network"), &network, mono(13., Weight::Medium));
        if let Some(pro_tx) = review.pro_tx.as_deref() {
            full_row(ui, a, "ProTxHash", pro_tx);
        }
        if let Some(hash) = review.consent_hash.as_deref() {
            full_row(ui, a, tr!("Consent hash"), hash);
        }
    }

    fn draw_terms(&self, ui: &mut Ui, a: &mut Assets, review: &SharedProposalReview) {
        let p = a.p;
        let title = if review.stage == SharedProposalStage::Draft {
            format!("{} \u{00b7} {}", tr!("Conditions"), tr!("Draft"))
        } else {
            tr!("Conditions").to_owned()
        };
        ui.add(para(&title, 14., Weight::SemiBold, p.text));
        full_row(
            ui,
            a,
            tr!("Operator public key"),
            &review.terms.operator_pub_key,
        );
        kv_row_fit(
            ui,
            &p,
            tr!("P2P addresses"),
            &review.terms.core_p2p_addrs,
            mono(13., Weight::Medium),
        );
        kv_row_fit(
            ui,
            &p,
            tr!("Voting address"),
            &crate::i18n::own(&review.terms.voting_address),
            mono(12., Weight::Medium),
        );
        kv_row_fit(
            ui,
            &p,
            tr!("Operator reward"),
            &basis_points(review.terms.operator_reward),
            mono(13., Weight::Medium),
        );
        if review.terms.early_period_blocks == 0 {
            ui.add(para(tr!("No early period."), 13., Weight::Regular, p.text));
        } else {
            kv_row_fit(
                ui,
                &p,
                tr!("Early period"),
                &crate::text::plural_in(
                    review.terms.early_period_blocks,
                    tr!("{} block"),
                    tr!("{} blocks"),
                ),
                mono(13., Weight::Medium),
            );
        }
        kv_row_fit(
            ui,
            &p,
            tr!("Early exit penalty"),
            &crate::format::balance(review.terms.early_penalty),
            mono(14., Weight::Medium),
        );
    }

    fn draw_own_contribution(
        &self,
        ui: &mut Ui,
        a: &mut Assets,
        review: &SharedProposalReview,
        own: &evolite_api::SharedProposalShare,
    ) {
        let p = a.p;
        let title = if review.stage == SharedProposalStage::Draft {
            format!("{} \u{00b7} {}", tr!("Contributions"), tr!("Draft"))
        } else {
            tr!("Contributions").to_owned()
        };
        ui.add(para(&title, 14., Weight::SemiBold, p.text));
        if review.own_inputs.is_empty() {
            kv_row_fit(
                ui,
                &p,
                tr!("Your inputs"),
                UNKNOWN,
                mono(13., Weight::Medium),
            );
        } else {
            ui.add(para(tr!("Your inputs"), 12., Weight::Medium, p.muted));
            for input in &review.own_inputs {
                full_id(ui, a, input, false);
            }
            ui.add_space(4.);
        }
        let contribution = review.contributions.iter().find(|c| c.label == own.label);
        let change_address = contribution
            .and_then(|c| c.change_address.as_deref())
            .map(crate::i18n::own)
            .unwrap_or_else(|| UNKNOWN.into());
        kv_row_fit(
            ui,
            &p,
            tr!("Change address"),
            &change_address,
            mono(12., Weight::Medium),
        );
        let change_amount = contribution
            .and_then(|c| c.change_amount)
            .map(crate::format::balance)
            .unwrap_or_else(|| UNKNOWN.into());
        kv_row_fit(
            ui,
            &p,
            tr!("Change amount"),
            &change_amount,
            mono(13., Weight::Medium),
        );
        let inputs_value = review
            .own_inputs_value
            .map(crate::format::balance)
            .unwrap_or_else(|| UNKNOWN.into());
        kv_row_fit(
            ui,
            &p,
            tr!("Your contribution"),
            &inputs_value,
            mono(14., Weight::Medium),
        );
        let fee = review
            .own_fee
            .map(crate::format::balance)
            .unwrap_or_else(|| UNKNOWN.into());
        kv_row_fit(ui, &p, tr!("Network fee"), &fee, mono(14., Weight::Medium));
    }

    fn zero_penalty(&self) -> bool {
        self.review.as_ref().is_some_and(|review| {
            review.terms.early_period_blocks > 0 && review.terms.early_penalty == 0
        })
    }

    fn draw_zero_penalty_warning(&self, ui: &mut Ui, a: &mut Assets) {
        let p = a.p;
        if self.zero_penalty() {
            notice(
                ui,
                a,
                "warning",
                p.accent,
                tr!(
                    "There is no early exit penalty: any participant can exit early for free, and the other participants carry the risk."
                ),
            );
        }
    }

    fn draw_proposal(&mut self, ui: &mut Ui, a: &mut Assets) {
        let p = a.p;
        let Some(review) = self.review.clone() else {
            return;
        };
        if review.stage == SharedProposalStage::Draft {
            notice(
                ui,
                a,
                "warning",
                p.accent,
                tr!("The conditions are not fixed yet. Signing is not available yet."),
            );
            ui.add_space(8.);
        }
        if let Some(error) = self.blocked() {
            if notice_with_action(
                ui,
                a,
                "warning",
                p.danger,
                msg_text(error),
                tr!("Open another file"),
            ) {
                self.start_loading();
                return;
            }
            ui.add_space(8.);
        } else if review.edited {
            if notice_with_action(
                ui,
                a,
                "warning",
                p.accent,
                tr!(
                    "This proposal was edited after it was copied. Ask the coordinator for a new copy."
                ),
                tr!("Open another file"),
            ) {
                self.start_loading();
                return;
            }
            ui.add_space(8.);
        }
        self.draw_zero_penalty_warning(ui, a);
        if self.zero_penalty() {
            ui.add_space(8.);
        }
        let own = review
            .own_share_index
            .and_then(|index| review.shares.get(usize::from(index)));
        match own {
            Some(own) => {
                let total: i64 = review.shares.iter().map(|share| share.amount).sum();
                let number = format!(
                    tr!("Share {} of {}"),
                    u32::from(review.own_share_index.unwrap_or(0)) + 1,
                    review.shares.len() as u32
                );
                let pct = percent(own.amount, total);
                kv_row_fit(
                    ui,
                    &p,
                    tr!("Your share"),
                    &format!(
                        tr!("{} of {}"),
                        crate::format::balance(own.amount),
                        crate::format::balance(total)
                    ),
                    mono(14., Weight::Medium),
                );
                kv_row_fit(
                    ui,
                    &p,
                    tr!("Share"),
                    &format!("{number} \u{00b7} {pct}"),
                    mono(13., Weight::Medium),
                );
            }
            None => {
                notice(
                    ui,
                    a,
                    "info",
                    p.muted,
                    tr!("This wallet does not own a share of this proposal."),
                );
                ui.add_space(8.);
            }
        }
        if own_signed_consent(&review) {
            ui.add_space(4.);
            notice(
                ui,
                a,
                "confirmed",
                p.accent,
                tr!(
                    "You already signed the consent for this proposal. Send the file back to the coordinator."
                ),
            );
            ui.add_space(4.);
        }
        self.draw_identity(ui, a, &review);
        kv_row_fit(
            ui,
            &p,
            tr!("Stage"),
            stage_name(review.stage),
            mono(13., Weight::Medium),
        );
        if review.stage != SharedProposalStage::Draft {
            ui.add_space(4.);
            ui.add(para(
                stage_notice(review.stage),
                13.,
                Weight::Regular,
                p.muted,
            ));
        }
        ui.add_space(8.);

        let draft = review.stage == SharedProposalStage::Draft;
        let shares_title = if draft {
            format!("{} \u{00b7} {}", tr!("Shares"), tr!("Draft"))
        } else {
            tr!("Shares").to_owned()
        };
        ui.add(para(&shares_title, 14., Weight::SemiBold, p.text));
        let total: i64 = review.shares.iter().map(|share| share.amount).sum();
        for (index, share) in review.shares.iter().enumerate() {
            let is_own = review.own_share_index == Some(index as u16);
            let label = if is_own {
                format!(
                    "{} \u{00b7} {}",
                    crate::i18n::own(&share.label),
                    tr!("Your share")
                )
            } else {
                crate::i18n::own(&share.label)
            };
            kv_row_fit(
                ui,
                &p,
                &label,
                &format!(
                    "{} \u{00b7} {}",
                    crate::format::balance(share.amount),
                    percent(share.amount, total)
                ),
                mono(14., Weight::Medium),
            );
            kv_row_fit(
                ui,
                &p,
                tr!("Owner address"),
                &crate::i18n::own(&share.owner_address),
                mono(12., Weight::Medium),
            );
            kv_row_fit(
                ui,
                &p,
                tr!("Share refund address"),
                &crate::i18n::own(&share.refund_address),
                mono(12., Weight::Medium),
            );
            if share.reward_address.trim().is_empty() {
                kv_row_fit_in(
                    ui,
                    &p,
                    tr!("Reward address"),
                    tr!("Rewards go to the refund address."),
                    sans(13., Weight::Regular),
                    p.muted,
                );
            } else {
                kv_row_fit(
                    ui,
                    &p,
                    tr!("Reward address"),
                    &crate::i18n::own(share.reward_address.trim()),
                    mono(12., Weight::Medium),
                );
            }
            if index + 1 < review.shares.len() {
                ui.add_space(6.);
            }
        }
        ui.add_space(8.);

        self.draw_terms(ui, a, &review);
        ui.add_space(8.);

        if let Some(own) = own {
            self.draw_own_contribution(ui, a, &review, own);
            ui.add_space(8.);
        }

        let signed_count = review.signed_shares.len() as u32;
        let total_shares = review.shares.len() as u32;
        let labels = review
            .signed_shares
            .iter()
            .filter_map(|index| review.shares.get(usize::from(*index)))
            .map(|share| crate::i18n::own(&share.label))
            .collect::<Vec<_>>()
            .join(", ");
        let signed = if labels.is_empty() {
            format!(tr!("{} of {}"), signed_count, total_shares)
        } else {
            format!(
                "{} \u{00b7} {labels}",
                format!(tr!("{} of {}"), signed_count, total_shares)
            )
        };
        kv_row_fit(
            ui,
            &p,
            tr!("Signed shares"),
            &signed,
            mono(13., Weight::Medium),
        );
    }

    fn draw_share_summary(&self, ui: &mut Ui, a: &mut Assets, review: &SharedProposalReview) {
        let p = a.p;
        self.draw_identity(ui, a, review);
        if let Some((own, total)) = own_share(review) {
            kv_row_fit(
                ui,
                &p,
                tr!("Your share"),
                &format!(
                    tr!("{} of {}"),
                    crate::format::balance(own.amount),
                    crate::format::balance(total)
                ),
                mono(14., Weight::Medium),
            );
            let index = review.own_share_index.unwrap_or(0);
            kv_row_fit(
                ui,
                &p,
                tr!("Share"),
                &format!(
                    "{} \u{00b7} {}",
                    format!(
                        tr!("Share {} of {}"),
                        u32::from(index) + 1,
                        review.shares.len() as u32
                    ),
                    percent(own.amount, total)
                ),
                mono(13., Weight::Medium),
            );
        }
    }

    fn draw_consent_summary(&self, ui: &mut Ui, a: &mut Assets) {
        let Some(review) = self.review.clone() else {
            return;
        };
        self.draw_share_summary(ui, a, &review);
        ui.add_space(6.);
        self.draw_terms(ui, a, &review);
        if let Some((own, _)) = own_share(&review) {
            ui.add_space(6.);
            self.draw_own_contribution(ui, a, &review, own);
        }
    }

    fn draw_funding_summary(&self, ui: &mut Ui, a: &mut Assets) {
        let Some(review) = self.review.clone() else {
            return;
        };
        self.draw_share_summary(ui, a, &review);
        if let Some((own, _)) = own_share(&review) {
            ui.add_space(6.);
            self.draw_own_contribution(ui, a, &review, own);
        }
    }

    fn draw_compact_summary(
        &self,
        ui: &mut Ui,
        p: &Palette,
        review: &SharedProposalReview,
        funding: bool,
    ) {
        let Some((own, total)) = own_share(review) else {
            return;
        };
        let session = format!(
            "{} \u{00b7} {} \u{00b7} {}",
            review.session_code, review.revision, review.fingerprint
        );
        kv_row_fit(
            ui,
            p,
            tr!("Session"),
            &crate::i18n::own(&session),
            mono(12., Weight::Medium),
        );
        kv_row_fit(
            ui,
            p,
            tr!("Your share"),
            &format!(
                "{} \u{00b7} {}",
                crate::format::balance(own.amount),
                percent(own.amount, total)
            ),
            mono(12., Weight::Medium),
        );
        if funding {
            let contribution = review
                .own_inputs_value
                .map(crate::format::balance)
                .unwrap_or_else(|| UNKNOWN.into());
            kv_row_fit(
                ui,
                p,
                tr!("Your contribution"),
                &contribution,
                mono(12., Weight::Medium),
            );
            let fee = review
                .own_fee
                .map(crate::format::balance)
                .unwrap_or_else(|| UNKNOWN.into());
            kv_row_fit(ui, p, tr!("Network fee"), &fee, mono(12., Weight::Medium));
        } else {
            kv_row_fit(
                ui,
                p,
                tr!("Early exit penalty"),
                &crate::format::balance(review.terms.early_penalty),
                mono(12., Weight::Medium),
            );
        }
    }

    fn draw_compact_columns(
        &mut self,
        ui: &mut Ui,
        a: &mut Assets,
        review: &SharedProposalReview,
        funding: bool,
    ) {
        let p = a.p;
        ui.columns(2, |cols| {
            cols[0].spacing_mut().item_spacing.y = 2.0;
            if self.zero_penalty() {
                self.draw_zero_penalty_warning(&mut cols[0], a);
                cols[0].add_space(2.0);
            }
            self.draw_compact_summary(&mut cols[0], &p, review, funding);
            let gap = Margin {
                left: 14,
                right: 0,
                top: 0,
                bottom: 0,
            };
            egui::Frame::new()
                .inner_margin(gap)
                .show(&mut cols[1], |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 4.0;
                    let consequence = if funding {
                        tr!("Signing the funding signs only your own inputs.")
                    } else {
                        tr!("Signing the consent confirms the conditions with your owner key.")
                    };
                    ui.add(para(consequence, 13., Weight::Regular, p.text));
                    ui.add_space(2.0);
                    self.draw_password_entry(ui, &p);
                    self.draw_password_status(ui, &p);
                });
        });
    }

    fn draw_password_entry(&mut self, ui: &mut Ui, p: &Palette) -> egui::Response {
        field_label(ui, p, tr!("Wallet password"));
        let resp = text_field_secret(
            ui,
            p,
            "shared-participation-password",
            &mut self.password,
            "",
            FieldKind::Password,
            |_| {},
        );
        if self.focus_password {
            resp.request_focus();
            self.focus_password = false;
        }
        resp
    }

    fn draw_password_field(&mut self, ui: &mut Ui, p: &Palette) -> egui::Response {
        ui.add(para(
            tr!("Confirm the signature with your wallet password."),
            14.,
            Weight::Regular,
            p.text,
        ));
        ui.add_space(4.);
        self.draw_password_entry(ui, p)
    }

    fn draw_password_status(&self, ui: &mut Ui, p: &Palette) {
        if matches!(self.error, Some(Msg::WrongPassword)) {
            ui.label(crate::components::danger_txt(
                p,
                tr!("Wrong password"),
                12.0,
            ));
        } else if self.password.is_empty() {
            ui.label(crate::components::muted_txt(
                p,
                tr!("Enter your wallet password to sign."),
                12.0,
            ));
        }
    }

    fn draw_consent(&mut self, ui: &mut Ui, a: &mut Assets) {
        let p = a.p;
        if let Some(error) = self.blocked() {
            crate::components::error_notice(ui, a, msg_text(error), None);
            ui.add_space(8.);
            if let Some(review) = self.review.clone() {
                self.draw_compact_summary(ui, &p, &review, false);
            }
            return;
        }
        let Some(review) = self.review.clone() else {
            return;
        };
        self.draw_compact_columns(ui, a, &review, false);
        if self.show_details {
            ui.add_space(8.);
            divider(ui, &p);
            ui.add_space(8.);
            self.draw_consent_summary(ui, a);
            ui.add_space(8.);
            ui.add(para(
                tr!("Signing the consent confirms the conditions with your owner key. The conditions cannot be changed after signing. Your contribution coins are reserved until the registration finishes."),
                13.,
                Weight::Regular,
                p.text,
            ));
        }
    }

    fn draw_funding(&mut self, ui: &mut Ui, a: &mut Assets) {
        let p = a.p;
        if let Some(error) = self.blocked() {
            crate::components::error_notice(ui, a, msg_text(error), None);
            ui.add_space(8.);
            if let Some(review) = self.review.clone() {
                self.draw_compact_summary(ui, &p, &review, true);
            }
            return;
        }
        let Some(review) = self.review.clone() else {
            return;
        };
        self.draw_compact_columns(ui, a, &review, true);
        if self.show_details {
            ui.add_space(8.);
            divider(ui, &p);
            ui.add_space(8.);
            self.draw_funding_summary(ui, a);
            ui.add_space(8.);
            ui.add(para(
                tr!("Signing the funding signs only your own inputs. Other participants' inputs are not signed or spent by your key. Your coins are reserved, and nothing is sent to the network."),
                13.,
                Weight::Regular,
                p.text,
            ));
        }
    }

    fn draw_signing_waiting(&self, ui: &mut Ui, a: &mut Assets, funding: bool) {
        let p = a.p;
        if self.zero_penalty() {
            self.draw_zero_penalty_warning(ui, a);
            ui.add_space(8.);
        }
        wait_row(ui, &p, tr!("Signing…"));
        ui.add_space(8.);
        if let Some(review) = self.review.clone() {
            self.draw_compact_summary(ui, &p, &review, funding);
        }
    }

    fn draw_tools(&mut self, ui: &mut Ui, a: &mut Assets, share: Option<&MasternodeShare>) {
        let p = a.p;
        let Some(share) = share else {
            return;
        };
        self.draw_share_heading(ui, a, share);
        if let Some(current) = Self::current_reward(share) {
            kv_row_fit(
                ui,
                &p,
                tr!("Current reward address"),
                &crate::i18n::own(current),
                mono(12., Weight::Medium),
            );
        }
        if !has_reward(share) {
            ui.add(para(
                tr!("Rewards now go to the share refund address."),
                13.,
                Weight::Regular,
                p.muted,
            ));
        }
        ui.add_space(8.);
        ui.add(para(
            tr!("The wallet will save the signed update to a file. Sending it to the network is a separate action."),
            13.,
            Weight::Regular,
            p.muted,
        ));
        ui.add_space(8.);
        ui.horizontal_wrapped(|ui| {
            if button(
                ui,
                a,
                tr!("Change reward address"),
                ButtonKind::Secondary,
                None,
            )
            .clicked()
            {
                self.view = View::RewardInput;
                self.reward_address.clear();
                self.error = None;
                self.clear_password();
            }
            if button(
                ui,
                a,
                tr!("Prepare standby exit"),
                ButtonKind::Secondary,
                None,
            )
            .clicked()
            {
                self.view = View::StandbyReview;
                self.error = None;
                self.clear_password();
            }
        });
    }

    fn draw_share_heading(&self, ui: &mut Ui, a: &mut Assets, share: &MasternodeShare) {
        let p = a.p;
        kv_row_fit(
            ui,
            &p,
            tr!("Masternode"),
            &crate::i18n::own(&self.service),
            mono(13., Weight::Medium),
        );
        full_row(ui, a, "ProTxHash", &self.node);
        kv_row_fit(
            ui,
            &p,
            tr!("Your share"),
            &format!(
                tr!("{} of {}"),
                crate::format::balance(share.mine),
                crate::format::balance(share.total)
            ),
            mono(14., Weight::Medium),
        );
        kv_row_fit(
            ui,
            &p,
            tr!("Share"),
            &format!(
                tr!("Share {} of {}"),
                u32::from(share.index) + 1,
                u32::from(share.of)
            ),
            mono(13., Weight::Medium),
        );
    }

    fn reward_problem(&self, share: &MasternodeShare) -> Option<&'static str> {
        let text = self.reward_address.trim();
        if text.is_empty() {
            return None;
        }
        match check(text, Network::Testnet) {
            CoreAddress::Here => {}
            CoreAddress::Other(_) => {
                return Some(tr!("This is not a Dash testnet address: check it."));
            }
            CoreAddress::Checksum | CoreAddress::Not => {
                return Some(tr!("Enter a Dash testnet P2PKH or P2SH address."));
            }
        }
        let current = Self::current_reward(share);
        if current == Some(text) {
            return Some(tr!("This is already the reward address."));
        }
        if let Some(review) = &self.review {
            if review.terms.voting_address == text
                || review
                    .shares
                    .iter()
                    .any(|share| share.owner_address == text)
            {
                return Some(tr!(
                    "The reward address must differ from the voting address and every owner address."
                ));
            }
        }
        None
    }

    fn current_reward(share: &MasternodeShare) -> Option<&str> {
        share
            .reward_address
            .as_deref()
            .filter(|address| !address.trim().is_empty())
            .or(share.refund_address.as_deref())
            .map(str::trim)
    }

    fn draw_reward_input(&mut self, ui: &mut Ui, a: &mut Assets, share: Option<&MasternodeShare>) {
        let p = a.p;
        let Some(share) = share else {
            return;
        };
        self.draw_share_heading(ui, a, share);
        if let Some(current) = Self::current_reward(share) {
            kv_row_fit(
                ui,
                &p,
                tr!("Current reward address"),
                &crate::i18n::own(current),
                mono(12., Weight::Medium),
            );
        } else {
            kv_row_fit(
                ui,
                &p,
                tr!("Current reward address"),
                UNKNOWN,
                mono(12., Weight::Medium),
            );
        }
        if !has_reward(share) {
            ui.add(para(
                tr!("Rewards now go to the share refund address."),
                13.,
                Weight::Regular,
                p.muted,
            ));
        }
        ui.add_space(8.);
        ui.add(para(
            tr!(
                "Only the reward address of this share changes. Past payments stay where they are."
            ),
            13.,
            Weight::Regular,
            p.text,
        ));
        ui.add_space(8.);
        field_label(ui, &p, tr!("New reward address"));
        let resp = text_field(
            ui,
            &p,
            "shared-reward-address",
            &mut self.reward_address,
            tr!("New reward address"),
            FieldKind::Text,
            |_| {},
        );
        let _ = resp;
        let problem = self.reward_problem(share);
        if let Some(problem) = problem {
            ui.label(crate::components::danger_txt(&p, problem, 12.0));
        } else if self.reward_address.trim().is_empty() {
            ui.label(crate::components::muted_txt(
                &p,
                tr!("Enter the new reward address to continue."),
                12.0,
            ));
        }
    }

    fn draw_reward_review(&mut self, ui: &mut Ui, a: &mut Assets, share: Option<&MasternodeShare>) {
        let p = a.p;
        let Some(share) = share else {
            return;
        };
        self.draw_share_heading(ui, a, share);
        ui.add_space(6.);
        if let Some(current) = Self::current_reward(share) {
            full_row(ui, a, tr!("Current reward address"), current);
        } else {
            full_row(ui, a, tr!("Current reward address"), UNKNOWN);
        }
        if !has_reward(share) {
            ui.add(para(
                tr!("Rewards now go to the share refund address."),
                13.,
                Weight::Regular,
                p.muted,
            ));
        }
        full_row(ui, a, tr!("New reward address"), self.reward_address.trim());
        ui.add_space(6.);
        ui.add(para(
            tr!(
                "Only the reward address of this share changes. Past payments stay where they are."
            ),
            13.,
            Weight::Regular,
            p.text,
        ));
        ui.add_space(8.);
        kv_row_fit(
            ui,
            &p,
            tr!("Network fee"),
            UNKNOWN,
            mono(14., Weight::Medium),
        );
        ui.add(para(
            tr!("The network fee is calculated at signing and paid from your regular coins."),
            13.,
            Weight::Regular,
            p.muted,
        ));
        ui.add_space(8.);
        ui.add(para(
            tr!("The wallet will save the signed update to a file. Sending it to the network is a separate action."),
            13.,
            Weight::Regular,
            p.muted,
        ));
    }

    fn draw_reward_password(
        &mut self,
        ui: &mut Ui,
        a: &mut Assets,
        share: Option<&MasternodeShare>,
    ) {
        let p = a.p;
        let Some(share) = share else {
            return;
        };
        self.draw_share_heading(ui, a, share);
        if let Some(current) = Self::current_reward(share) {
            kv_row_fit(
                ui,
                &p,
                tr!("Current reward address"),
                &crate::i18n::own(current),
                mono(12., Weight::Medium),
            );
        }
        kv_row_fit(
            ui,
            &p,
            tr!("New reward address"),
            &crate::i18n::own(self.reward_address.trim()),
            mono(12., Weight::Medium),
        );
        ui.add_space(8.);
        ui.add(para(
            tr!(
                "Signing saves the signed update on this computer. Nothing is sent to the network."
            ),
            13.,
            Weight::Regular,
            p.text,
        ));
        if let Some(error) = self.error
            && !matches!(error, Msg::WrongPassword)
        {
            ui.add_space(8.);
            crate::components::error_notice(ui, a, msg_text(error), None);
        }
        ui.add_space(8.);
        self.draw_password_field(ui, &p);
        self.draw_password_status(ui, &p);
    }

    fn draw_reward_saved(&mut self, ui: &mut Ui, a: &mut Assets, share: Option<&MasternodeShare>) {
        let p = a.p;
        if let Some(share) = share {
            self.draw_share_heading(ui, a, share);
            ui.add_space(6.);
        }
        ui.add(para(
            tr!("The signed update was saved on this computer. It was not sent to the network."),
            14.,
            Weight::Regular,
            p.text,
        ));
        if let Some(name) = &self.destination {
            ui.add_space(8.);
            ui.label(crate::i18n::own(name));
        }
        ui.add_space(8.);
        ui.add(para(
            tr!("Send it to the network yourself in Dash Core or another tool outside evolite."),
            13.,
            Weight::Regular,
            p.muted,
        ));
    }

    fn standby_amounts(share: &MasternodeShare, early_active: bool) -> (i64, Option<i64>) {
        let full = share.mine - STANDBY_FEE as i64;
        let immediate = (early_active && share.penalty > 0)
            .then(|| share.mine - share.penalty - STANDBY_FEE as i64);
        (full, immediate)
    }

    fn early_active(share: &MasternodeShare, cx: &Ctx) -> bool {
        share
            .early_until
            .is_some_and(|until| until > cx.snap.sync.tip_height)
    }

    fn estimate(block: u32, cx: &Ctx) -> String {
        // Dash Core targets 2.5 minutes per block; the estimate is marked with a tilde.
        let tip = cx.snap.sync.tip_height;
        let minutes = u64::from(block.saturating_sub(tip)) * 5 / 2;
        let at = cx.now.timestamp() + minutes as i64 * 60;
        crate::text::date_time_in_line(at, cx.now)
    }

    fn draw_standby_object(&self, ui: &mut Ui, a: &mut Assets, share: &MasternodeShare) {
        let p = a.p;
        self.draw_share_heading(ui, a, share);
        match share.refund_address.as_deref() {
            Some(address) if !address.trim().is_empty() => {
                full_row(ui, a, tr!("Share refund address"), address.trim())
            }
            _ => kv_row_fit(
                ui,
                &p,
                tr!("Share refund address"),
                UNKNOWN,
                mono(12., Weight::Medium),
            ),
        }
    }

    fn draw_standby_summary(
        &self,
        ui: &mut Ui,
        a: &mut Assets,
        cx: &Ctx,
        share: Option<&MasternodeShare>,
    ) {
        let p = a.p;
        let Some(share) = share else {
            return;
        };
        let early_active = Self::early_active(share, cx);
        let (full, immediate) = Self::standby_amounts(share, early_active);
        self.draw_standby_object(ui, a, share);
        kv_row_fit(
            ui,
            &p,
            tr!("Full refund"),
            &crate::format::balance(full),
            mono(14., Weight::Medium),
        );
        if let Some(immediate) = immediate {
            kv_row_fit(
                ui,
                &p,
                tr!("Immediate exit with penalty"),
                &crate::format::balance(immediate),
                mono(14., Weight::Medium),
            );
        }
    }

    fn draw_standby_warning(&self, ui: &mut Ui, a: &mut Assets) {
        danger_warning(
            ui,
            a,
            tr!(
                "The file holds signed exit transactions. Anyone who gets the file can send them to the network and start the exit, immediately and with the penalty if the file has the immediate variant. Keep the file private: evolite sends nothing and cannot cancel what is already sent."
            ),
        );
    }

    fn draw_standby_review(
        &mut self,
        ui: &mut Ui,
        a: &mut Assets,
        cx: &Ctx,
        share: Option<&MasternodeShare>,
    ) {
        let p = a.p;
        let Some(share) = share else {
            return;
        };
        self.draw_standby_object(ui, a, share);
        let early_active = Self::early_active(share, cx);
        if share.early_until.is_none() {
            ui.add(para(tr!("No early period."), 13., Weight::Regular, p.text));
        } else if early_active {
            if let Some(until) = share.early_until {
                kv_row_fit(
                    ui,
                    &p,
                    tr!("Early period"),
                    &format!(
                        tr!("Until block {} (≈ {})"),
                        until,
                        Self::estimate(until, cx)
                    ),
                    mono(13., Weight::Medium),
                );
            }
        } else if let Some(until) = share.early_until {
            ui.add(para(
                &format!(tr!("The early period has passed (block {})."), until),
                13.,
                Weight::Medium,
                p.text,
            ));
        }
        let penalty = if early_active {
            crate::format::balance(share.penalty)
        } else {
            tr!("Not applied").to_owned()
        };
        kv_row_fit(
            ui,
            &p,
            tr!("Early exit penalty"),
            &penalty,
            mono(14., Weight::Medium),
        );
        kv_row_fit(
            ui,
            &p,
            tr!("Network fee"),
            &crate::format::balance(STANDBY_FEE as i64),
            mono(14., Weight::Medium),
        );
        ui.add(para(
            tr!("Fixed 1 000 duffs fee, the same as in the exit screen."),
            12.,
            Weight::Regular,
            p.muted,
        ));
        ui.add_space(8.);

        let (full, immediate) = Self::standby_amounts(share, early_active);
        ui.add(para(tr!("Full refund"), 14., Weight::SemiBold, p.text));
        kv_row_fit(
            ui,
            &p,
            tr!("Your share"),
            &crate::format::balance(share.mine),
            mono(13., Weight::Medium),
        );
        kv_row_fit(
            ui,
            &p,
            tr!("Network fee"),
            &crate::format::balance(-(STANDBY_FEE as i64)),
            mono(13., Weight::Medium),
        );
        divider(ui, &p);
        kv_row_fit(
            ui,
            &p,
            tr!("Amount to return"),
            &crate::format::balance(full),
            mono(19., Weight::SemiBold),
        );
        if early_active && share.early_until.is_some() {
            if let Some(until) = share.early_until {
                ui.add(para(
                    &format!(
                        tr!("From block {} (≈ {})"),
                        until,
                        Self::estimate(until, cx)
                    ),
                    13.,
                    Weight::Regular,
                    p.muted,
                ));
            }
        } else {
            ui.add(para(tr!("Available now"), 13., Weight::Regular, p.muted));
        }

        if early_active && share.penalty == 0 {
            ui.add_space(8.);
            notice(
                ui,
                a,
                "warning",
                p.accent,
                tr!(
                    "There is no early exit penalty: any participant can exit early for free, and the other participants carry the risk."
                ),
            );
            ui.add_space(4.);
            ui.add(para(
                tr!("Only the full refund variant is included in the file."),
                13.,
                Weight::Regular,
                p.text,
            ));
        } else if let Some(immediate) = immediate {
            ui.add_space(10.);
            ui.add(para(
                tr!("Immediate exit with penalty"),
                14.,
                Weight::SemiBold,
                p.text,
            ));
            kv_row_fit(
                ui,
                &p,
                tr!("Your share"),
                &crate::format::balance(share.mine),
                mono(13., Weight::Medium),
            );
            kv_row_fit(
                ui,
                &p,
                tr!("Early exit penalty"),
                &crate::format::balance(-share.penalty),
                mono(13., Weight::Medium),
            );
            kv_row_fit(
                ui,
                &p,
                tr!("Network fee"),
                &crate::format::balance(-(STANDBY_FEE as i64)),
                mono(13., Weight::Medium),
            );
            divider(ui, &p);
            kv_row_fit(
                ui,
                &p,
                tr!("Amount to return"),
                &crate::format::balance(immediate),
                mono(19., Weight::SemiBold),
            );
            ui.add(para(tr!("Available now"), 13., Weight::Regular, p.muted));
        }
        ui.add_space(10.);
        self.draw_standby_warning(ui, a);
        ui.add_space(8.);
        ui.add(para(
            tr!("The wallet will save the signed file on this computer. Nothing is sent to the network."),
            13.,
            Weight::Regular,
            p.muted,
        ));
    }

    fn draw_standby_password(
        &mut self,
        ui: &mut Ui,
        a: &mut Assets,
        cx: &Ctx,
        share: Option<&MasternodeShare>,
    ) {
        let p = a.p;
        self.draw_standby_summary(ui, a, cx, share);
        ui.add_space(8.);
        self.draw_standby_warning(ui, a);
        if let Some(error) = self.error
            && !matches!(error, Msg::WrongPassword)
        {
            ui.add_space(8.);
            crate::components::error_notice(ui, a, msg_text(error), None);
        }
        ui.add_space(8.);
        self.draw_password_field(ui, &p);
        self.draw_password_status(ui, &p);
    }

    fn draw_standby_saved(&mut self, ui: &mut Ui, a: &mut Assets) {
        let p = a.p;
        ui.add(para(
            tr!("The standby file was saved on this computer. Nothing was sent to the network."),
            14.,
            Weight::Regular,
            p.text,
        ));
        if let Some(name) = &self.destination {
            ui.add_space(8.);
            ui.label(crate::i18n::own(name));
        }
        ui.add_space(8.);
        self.draw_standby_warning(ui, a);
        ui.add_space(8.);
        ui.add(para(
            tr!("Send it to the network yourself in Dash Core or another tool outside evolite."),
            13.,
            Weight::Regular,
            p.muted,
        ));
    }

    fn draw_buttons(
        &mut self,
        ui: &mut Ui,
        a: &mut Assets,
        _cx: &mut Ctx,
        share: Option<&MasternodeShare>,
    ) {
        match self.view {
            View::ProposalEmpty => {
                let mut back = false;
                let mut open = false;
                button_row(ui, |ui| {
                    back = button(ui, a, tr!("Back"), ButtonKind::Ghost, None).clicked();
                    open = button(ui, a, tr!("Choose file…"), ButtonKind::Primary, None).clicked();
                });
                if back {
                    self.close();
                } else if open {
                    self.start_loading();
                }
            }
            View::ProposalLoading => {
                button_enabled(ui, a, tr!("Back"), ButtonKind::Ghost, None, false);
            }
            View::ProposalError => {
                let mut back = false;
                let mut open = false;
                button_row(ui, |ui| {
                    back = button(ui, a, tr!("Back"), ButtonKind::Ghost, None).clicked();
                    open = button(ui, a, tr!("Choose file…"), ButtonKind::Primary, None).clicked();
                });
                if back {
                    self.close();
                } else if open {
                    self.start_loading();
                }
            }
            View::Proposal => {
                let Some(review) = self.review.clone() else {
                    return;
                };
                let own = review.own_share_index;
                // In `Combined` the consent signatures are already collected; only the
                // consent step is blocked by an own signature in `signed_shares`.
                let own_signed = own_signed_consent(&review);
                let blocked = self.blocked().is_some();
                let action = if review.edited || own.is_none() || own_signed || blocked {
                    None
                } else {
                    match review.stage {
                        SharedProposalStage::Frozen | SharedProposalStage::Signing => Some(true),
                        SharedProposalStage::Combined => Some(false),
                        _ => None,
                    }
                };
                let other = own_signed;
                let mut back = false;
                let mut consent = false;
                let mut funding = false;
                let mut another = false;
                button_row(ui, |ui| {
                    back = button(ui, a, tr!("Back"), ButtonKind::Ghost, None).clicked();
                    if other {
                        another =
                            button(ui, a, tr!("Open another file"), ButtonKind::Secondary, None)
                                .clicked();
                    }
                    match action {
                        Some(true) => {
                            consent = button(ui, a, tr!("Sign consent"), ButtonKind::Primary, None)
                                .clicked();
                        }
                        Some(false) => {
                            funding = button(ui, a, tr!("Sign funding"), ButtonKind::Primary, None)
                                .clicked();
                        }
                        None => {}
                    }
                });
                if back {
                    self.close();
                } else if another {
                    self.start_loading();
                } else if consent {
                    self.view = View::Consent;
                    self.error = None;
                    self.clear_password();
                } else if funding {
                    self.view = View::Funding;
                    self.error = None;
                    self.clear_password();
                }
            }
            View::Consent => {
                let mut back = false;
                let mut go = false;
                let mut another = false;
                let blocked = self.blocked().is_some();
                let ready = !self.password.is_empty() && !blocked;
                button_row(ui, |ui| {
                    back = button(ui, a, tr!("Back"), ButtonKind::Ghost, None).clicked();
                    if blocked {
                        another =
                            button(ui, a, tr!("Open another file"), ButtonKind::Secondary, None)
                                .clicked();
                    } else {
                        go = button_enabled(
                            ui,
                            a,
                            tr!("Sign consent"),
                            ButtonKind::Primary,
                            None,
                            ready,
                        )
                        .clicked();
                    }
                });
                if back {
                    self.return_to_proposal();
                } else if another {
                    self.start_loading();
                } else if go {
                    self.takes_password(
                        View::ConsentWaiting,
                        "shared-proposal-consent-signed.json",
                    );
                }
            }
            View::ConsentWaiting => {}
            View::ConsentSaved => {
                if button(
                    ui,
                    a,
                    tr!("Back to masternodes"),
                    ButtonKind::Secondary,
                    None,
                )
                .clicked()
                {
                    self.close();
                }
            }
            View::Funding => {
                let blocked = self.blocked().is_some();
                let ready = !self.password.is_empty() && !blocked;
                let mut back = false;
                let mut go = false;
                let mut another = false;
                button_row(ui, |ui| {
                    back = button(ui, a, tr!("Back"), ButtonKind::Ghost, None).clicked();
                    if blocked {
                        another =
                            button(ui, a, tr!("Open another file"), ButtonKind::Secondary, None)
                                .clicked();
                    } else {
                        go = button_enabled(
                            ui,
                            a,
                            tr!("Sign funding"),
                            ButtonKind::Primary,
                            None,
                            ready,
                        )
                        .clicked();
                    }
                });
                if back {
                    self.return_to_proposal();
                } else if another {
                    self.start_loading();
                } else if go {
                    self.takes_password(
                        View::FundingWaiting,
                        "shared-proposal-funding-signed.json",
                    );
                }
            }
            View::FundingWaiting => {}
            View::FundingSaved => {
                if button(
                    ui,
                    a,
                    tr!("Back to masternodes"),
                    ButtonKind::Secondary,
                    None,
                )
                .clicked()
                {
                    self.close();
                }
            }
            View::Tools => {
                if button(ui, a, tr!("Back to masternodes"), ButtonKind::Ghost, None).clicked() {
                    self.close();
                }
            }
            View::RewardInput => {
                let problem = share.and_then(|share| self.reward_problem(share));
                let ready = !self.reward_address.trim().is_empty() && problem.is_none();
                let mut back = false;
                let mut next = false;
                button_row(ui, |ui| {
                    back = button(ui, a, tr!("Back"), ButtonKind::Ghost, None).clicked();
                    next = button_enabled(ui, a, tr!("Continue"), ButtonKind::Primary, None, ready)
                        .clicked();
                });
                if back {
                    self.view = View::Tools;
                    self.error = None;
                } else if next {
                    self.view = View::RewardReview;
                    self.error = None;
                    self.clear_password();
                }
            }
            View::RewardReview => {
                let mut back = false;
                let mut next = false;
                button_row(ui, |ui| {
                    back = button(ui, a, tr!("Back"), ButtonKind::Ghost, None).clicked();
                    next = button(ui, a, tr!("Continue"), ButtonKind::Primary, None).clicked();
                });
                if back {
                    self.view = View::RewardInput;
                    self.error = None;
                } else if next {
                    self.view = View::RewardPassword;
                    self.error = None;
                    self.clear_password();
                }
            }
            View::RewardPassword => {
                let ready = !self.password.is_empty();
                let mut back = false;
                let mut go = false;
                button_row(ui, |ui| {
                    back = button(ui, a, tr!("Back"), ButtonKind::Ghost, None).clicked();
                    go = button_enabled(
                        ui,
                        a,
                        tr!("Sign and save…"),
                        ButtonKind::Primary,
                        None,
                        ready,
                    )
                    .clicked();
                });
                if back {
                    self.view = View::RewardReview;
                    self.error = None;
                    self.clear_password();
                } else if go {
                    self.takes_password(View::RewardWaiting, "reward-update.hex");
                }
            }
            View::RewardWaiting => {}
            View::RewardSaved => {
                if button(ui, a, tr!("Back to share"), ButtonKind::Secondary, None).clicked() {
                    self.view = View::Tools;
                    self.error = None;
                    self.clear_password();
                }
            }
            View::StandbyReview => {
                let not_cover = share.is_some_and(|share| {
                    let early_active = Self::early_active(share, _cx);
                    let (full, immediate) = Self::standby_amounts(share, early_active);
                    full < 0
                        || (early_active && share.mine < share.penalty)
                        || immediate.is_some_and(|amount| amount < 0)
                });
                let ready = !not_cover;
                if not_cover {
                    ui.label(crate::components::danger_txt(
                        &a.p,
                        msg_text(Msg::NotCover),
                        13.0,
                    ));
                    ui.add_space(4.);
                }
                let mut back = false;
                let mut next = false;
                button_row(ui, |ui| {
                    back = button(ui, a, tr!("Back"), ButtonKind::Ghost, None).clicked();
                    next = button_enabled(
                        ui,
                        a,
                        tr!("Prepare standby exit"),
                        ButtonKind::Primary,
                        None,
                        ready,
                    )
                    .clicked();
                });
                if back {
                    self.view = View::Tools;
                    self.error = None;
                } else if next {
                    self.view = View::StandbyPassword;
                    self.error = None;
                    self.clear_password();
                }
            }
            View::StandbyPassword => {
                let ready = !self.password.is_empty();
                let mut back = false;
                let mut go = false;
                button_row(ui, |ui| {
                    back = button(ui, a, tr!("Back"), ButtonKind::Ghost, None).clicked();
                    go = button_enabled(
                        ui,
                        a,
                        tr!("Sign and save…"),
                        ButtonKind::Primary,
                        None,
                        ready,
                    )
                    .clicked();
                });
                if back {
                    self.view = View::StandbyReview;
                    self.error = None;
                    self.clear_password();
                } else if go {
                    self.takes_password(View::StandbyWaiting, "standby-dissolution.txt");
                }
            }
            View::StandbyWaiting => {}
            View::StandbySaved => {
                if button(ui, a, tr!("Back to share"), ButtonKind::Secondary, None).clicked() {
                    self.view = View::Tools;
                    self.error = None;
                    self.clear_password();
                }
            }
            View::Closed => {}
        }
    }
}

fn eligible_node(node: &Masternode) -> bool {
    node.kind == MasternodeKind::Regular
        && matches!(
            node.status,
            MasternodeStatus::Active | MasternodeStatus::PoseBanned
        )
        && node.share.is_some()
}

fn has_reward(share: &MasternodeShare) -> bool {
    share
        .reward_address
        .as_deref()
        .is_some_and(|address| !address.trim().is_empty())
}

fn own_signed_consent(review: &SharedProposalReview) -> bool {
    matches!(
        review.stage,
        SharedProposalStage::Frozen | SharedProposalStage::Signing
    ) && review
        .own_share_index
        .is_some_and(|index| review.signed_shares.contains(&index))
}

fn stage_name(stage: SharedProposalStage) -> &'static str {
    match stage {
        SharedProposalStage::Draft => tr!("Draft"),
        SharedProposalStage::Frozen => tr!("Frozen"),
        SharedProposalStage::Signing => tr!("Signing stage"),
        SharedProposalStage::Combined => tr!("Combined"),
        SharedProposalStage::FundingSigned => tr!("Funding signed"),
        SharedProposalStage::Broadcast => tr!("Broadcast"),
    }
}

fn stage_notice(stage: SharedProposalStage) -> &'static str {
    match stage {
        SharedProposalStage::Draft => {
            tr!("The conditions are not fixed yet. Signing is not available yet.")
        }
        SharedProposalStage::Frozen | SharedProposalStage::Signing => {
            tr!("The coordinator waits for the participants' consent signatures.")
        }
        SharedProposalStage::Combined => {
            tr!("The consent signatures are collected. Your funding signature is next.")
        }
        SharedProposalStage::FundingSigned | SharedProposalStage::Broadcast => {
            tr!("The funding signature is added. The next step is outside evolite.")
        }
    }
}

fn own_share(review: &SharedProposalReview) -> Option<(&evolite_api::SharedProposalShare, i64)> {
    let own = review
        .own_share_index
        .and_then(|index| review.shares.get(usize::from(index)))?;
    let total: i64 = review.shares.iter().map(|share| share.amount).sum();
    Some((own, total))
}

fn percent(amount: i64, total: i64) -> String {
    if crate::format::display().hide {
        return crate::format::mask("100%");
    }
    if total <= 0 {
        return UNKNOWN.into();
    }
    let pct = ((amount as i128 * 100 + i128::from(total) / 2) / i128::from(total)) as i64;
    format!("{pct}%")
}

fn basis_points(bp: u16) -> String {
    let whole = bp / 100;
    let frac = bp % 100;
    if frac == 0 {
        return format!("{whole}%");
    }
    let mark = crate::i18n::separators_in(crate::i18n::current()).1;
    if frac % 10 == 0 {
        format!("{whole}{mark}{}%", frac / 10)
    } else {
        format!("{whole}{mark}{frac:02}%")
    }
}

fn full_row(ui: &mut Ui, a: &mut Assets, label: &str, id: &str) {
    let p = a.p;
    ui.add(para(label, 12., Weight::Medium, p.muted).line_height(16.0));
    full_id(ui, a, id, false);
    ui.add_space(4.);
}

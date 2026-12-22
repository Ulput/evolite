//! Masternode registration: the five-step dialog wizard (type, collateral, keys, operator
//! service, review and password), pending outcomes and the R-6 operator secret.
mod r6;

use crate::components::{
    Assets, ButtonKind, Dialog, FieldKind, Part, button, button_enabled, button_row,
    confirmed_notice, copy_icon_at, danger_para, field_label, full_id, info_notice, kv_row_fit,
    muted_para, named_choice, para, secret_password, text_action, text_field, text_field_secret,
    warning_notice,
};
use crate::context::Ctx;
use crate::screen_state::{ScreenState, Why};
use crate::screens::pause::Cut;
use crate::theme::{Weight, mono};
use egui::{CornerRadius, Margin, Sense, Stroke, StrokeKind, Ui, vec2};
use evolite_api::registration::{
    DEFAULT_OPERATOR_REWARD, PendingRegistration, RegistrationCollateralMethod, RegistrationDraft,
    RegistrationPreview, RegistrationState, RegistrationStatus, RegistrationSubmitResult,
    RegistrationTerms, RegistrationTransfer, RegistrationTransferState,
};
use evolite_api::{Command, CoreError, MasternodeKind, SyncStage, Timestamp};
use std::net::SocketAddrV4;
use std::str::FromStr;
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Step {
    Type,
    Collateral,
    Existing,
    Transfer,
    TransferPending,
    TransferConfirmed,
    Internal,
    Keys,
    Service,
    Review,
    Waiting,
    Unknown,
    NotFound,
    Rejected,
    Success,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LookupFailure {
    Sync,
    Unverified,
    Resolving,
}

#[derive(Default)]
struct PasswordInput {
    password: crate::secret::Secret<String>,
    wrong: bool,
    refused: Option<Timestamp>,
}

impl PasswordInput {
    fn forget(&mut self) {
        self.password.forget();
        self.wrong = false;
    }
    fn on_error(&mut self, error: &CoreError) -> bool {
        match error {
            CoreError::WrongPassword => {
                self.password.forget();
                self.wrong = true;
                self.refused = None;
                true
            }
            CoreError::TooManyTries { until } => {
                self.password.forget();
                self.wrong = false;
                self.refused = Some(*until);
                true
            }
            _ => {
                self.password.forget();
                false
            }
        }
    }
    fn on_ok(&mut self) {
        self.password.forget();
        self.wrong = false;
        self.refused = None;
    }
}

#[derive(Default)]
pub(crate) struct Registration {
    step: Option<Step>,
    kind: Option<MasternodeKind>,
    method: Option<RegistrationCollateralMethod>,
    serial: u64,
    // Collateral lookup of an existing receipt.
    request: Option<u64>,
    requested_selection: Option<String>,
    coins: Option<Vec<String>>,
    selected: Option<String>,
    failure: Option<LookupFailure>,
    selection_lost: bool,
    /// The sync stage last seen while the dialog was drawn: a «not synced» answer is asked
    /// again at once when it moves.
    sync_seen: Option<SyncStage>,
    /// The rule of asking a «not synced» collateral lookup again.
    retry: evolite_api::retry::Retry,
    after_recheck: Option<Step>,
    resolving_retries: u32,
    retry_at: Option<Instant>,
    // Draft and its keys.
    draft: Option<RegistrationDraft>,
    draft_ask: Option<u64>,
    draft_error: Option<CoreError>,
    advanced_keys: bool,
    // Collateral transfer.
    transfer_txid: Option<String>,
    transfer_outpoint: Option<String>,
    transfer_ask: Option<u64>,
    transfer_check_ask: Option<u64>,
    transfer_checking: bool,
    transfer_error: Option<CoreError>,
    transfer_password: PasswordInput,
    // Operator service and R-6.
    service: String,
    separate: bool,
    operator_key: String,
    address_error: Option<&'static str>,
    operator_error: Option<&'static str>,
    bls: r6::BlsReveal,
    secret_ask: Option<u64>,
    // Preview and review.
    preview_ask: Option<u64>,
    preview: Option<RegistrationPreview>,
    preview_terms: Option<RegistrationTerms>,
    preview_error: Option<CoreError>,
    review_password: PasswordInput,
    submit_ask: Option<u64>,
    submit_error: Option<CoreError>,
    resending: bool,
    // Pending outcomes.
    pending_id: Option<String>,
    pending_kind: Option<MasternodeKind>,
    pending_service: Option<String>,
    pending_collateral: Option<String>,
    status_ask: Option<u64>,
    checking: bool,
    status_error: Option<CoreError>,
    rejection_reason: Option<String>,
    cut: Cut,
    outbox: Vec<Command>,
    wipe_requested: bool,
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

fn amount_text(kind: MasternodeKind) -> &'static str {
    if crate::format::display().hide {
        return "•••• DASH";
    }
    match kind {
        MasternodeKind::Regular => tr!("1 000 DASH"),
        MasternodeKind::Evonode => tr!("4 000 DASH"),
    }
}

fn operator_reward_text(reward: u16) -> String {
    let whole = reward / 100;
    let frac = reward % 100;
    match frac {
        0 => format!("{whole}%"),
        f if f % 10 == 0 => format!("{whole}.{}%", f / 10),
        f => format!("{whole}.{f:02}%"),
    }
}

fn kind_amount(kind: MasternodeKind) -> String {
    if crate::format::display().hide {
        return format!(
            "{} · {}",
            crate::i18n::spoken(super::kind_label(kind)),
            amount_text(kind)
        );
    }
    match kind {
        MasternodeKind::Regular => tr!("Masternode · 1 000 DASH"),
        MasternodeKind::Evonode => tr!("EvoNode · 4 000 DASH"),
    }
    .to_owned()
}

fn service_address_error(text: &str) -> Option<&'static str> {
    let text = text.trim();
    if text.is_empty() || !text.contains(':') {
        return Some(tr!("Specify a port: for example, 203.0.113.7:19999."));
    }
    if SocketAddrV4::from_str(text).is_ok() {
        return None;
    }
    match text.rsplit_once(':') {
        Some((ip, port)) => {
            if ip.parse::<std::net::Ipv4Addr>().is_err() {
                Some(tr!(
                    "Check the server address: IP:port, for example 203.0.113.7:19999."
                ))
            } else if port.is_empty() || port.parse::<u16>().is_err() {
                Some(tr!("Specify a port: for example, 203.0.113.7:19999."))
            } else {
                Some(tr!(
                    "Check the server address: IP:port, for example 203.0.113.7:19999."
                ))
            }
        }
        None => Some(tr!("Specify a port: for example, 203.0.113.7:19999.")),
    }
}

fn hex_of_len(text: &str, len: usize) -> bool {
    let text = text.trim();
    text.len() == len && text.bytes().all(|b| b.is_ascii_hexdigit())
}

impl Registration {
    pub(crate) fn open(&mut self) {
        self.leave();
        self.kind = Some(MasternodeKind::Regular);
        self.step = Some(Step::Type);
    }

    pub(crate) fn open_pending(&mut self, pending: &PendingRegistration, cx: &mut Ctx) {
        let wipe = self.leave();
        self.wipe_requested = wipe;
        self.kind = Some(pending.kind);
        self.pending_kind = Some(pending.kind);
        self.pending_id = Some(pending.id.clone());
        self.pending_service = pending.service.clone();
        self.pending_collateral = pending.collateral.clone();
        self.step = Some(match pending.state {
            RegistrationState::Pending => Step::Waiting,
            RegistrationState::Unknown => Step::Unknown,
            RegistrationState::NotFound => Step::NotFound,
        });
        self.send_status_check(cx);
    }

    /// Resets the wizard; returns whether a shown operator secret needs the clipboard wiped.
    pub(crate) fn leave(&mut self) -> bool {
        let was_shown = self.bls.leave();
        let serial = self.serial;
        let wipe = self.wipe_requested || was_shown;
        *self = Self {
            serial,
            wipe_requested: wipe,
            ..Default::default()
        };
        wipe
    }

    fn ask(&mut self) -> u64 {
        self.serial = self.serial.wrapping_add(1);
        self.serial
    }

    /// `--screen masternode-register*`: opens a registration page and its draft lookup.
    #[cfg(feature = "dev-tools")]
    pub(crate) fn preset(&mut self, name: &str) -> Option<Command> {
        self.leave();
        match name {
            "masternode-register" => {
                self.open();
                None
            }
            "masternode-register-evonode" => {
                self.open();
                self.kind = Some(MasternodeKind::Evonode);
                None
            }
            "masternode-register-method" => {
                self.open();
                self.step = Some(Step::Collateral);
                Some(self.start_draft(MasternodeKind::Regular))
            }
            "masternode-register-no-collateral" => {
                self.open();
                self.step = Some(Step::Existing);
                Some(self.start_draft(MasternodeKind::Regular))
            }
            "masternode-register-evonode-method" => {
                self.open();
                self.kind = Some(MasternodeKind::Evonode);
                self.step = Some(Step::Existing);
                Some(self.start_draft(MasternodeKind::Evonode))
            }
            "masternode-register-existing" => {
                self.open();
                self.step = Some(Step::Existing);
                Some(self.start_draft(MasternodeKind::Regular))
            }
            "masternode-register-selected" => {
                self.open();
                self.step = Some(Step::Keys);
                Some(self.start_draft(MasternodeKind::Regular))
            }
            "masternode-register-transfer" => {
                self.open();
                self.step = Some(Step::Transfer);
                Some(self.start_draft(MasternodeKind::Regular))
            }
            "masternode-register-internal" => {
                self.open();
                self.step = Some(Step::Internal);
                Some(self.start_draft(MasternodeKind::Regular))
            }
            _ => {
                self.leave();
                None
            }
        }
    }

    fn start_draft(&mut self, kind: MasternodeKind) -> Command {
        let ask = self.ask();
        self.draft_ask = Some(ask);
        self.draft = None;
        self.draft_error = None;
        self.kind = Some(kind);
        Command::PrepareRegistration { ask, kind }
    }

    fn query(&mut self, kind: MasternodeKind, recheck: bool) -> Command {
        let ask = self.ask();
        self.request = Some(ask);
        self.requested_selection = if recheck { self.selected.clone() } else { None };
        self.failure = None;
        self.selection_lost = false;
        self.retry_at = None;
        if !recheck {
            self.coins = None;
            self.selected = None;
        }
        Command::ListRegistrationCollateral { ask, kind }
    }

    pub(crate) fn on_collateral(&mut self, ask: u64, result: &Result<Vec<String>, CoreError>) {
        if self.request != Some(ask) {
            return;
        }
        self.request = None;
        let requested = self.requested_selection.take();
        if let Err(CoreError::CollateralResolving) = result {
            if self.resolving_retries >= 5 {
                self.failure = Some(LookupFailure::Unverified);
                self.retry_at = None;
            } else {
                self.failure = Some(LookupFailure::Resolving);
                self.retry_at = Some(Instant::now() + Duration::from_secs(1));
            }
            self.coins = None;
            self.selected = None;
            self.selection_lost = false;
            return;
        }
        self.resolving_retries = 0;
        self.retry_at = None;
        self.failure = result.as_ref().err().map(|error| match error {
            CoreError::NotSynced => LookupFailure::Sync,
            _ => LookupFailure::Unverified,
        });
        let Ok(coins) = result.as_ref().cloned() else {
            self.coins = None;
            self.selected = None;
            self.selection_lost = false;
            return;
        };
        if let Some(id) = requested {
            if coins.contains(&id) {
                self.selected = Some(id);
                if self.after_recheck == Some(Step::Keys) {
                    self.method = Some(RegistrationCollateralMethod::Existing);
                    self.step = Some(Step::Keys);
                }
            } else {
                self.selected = None;
                self.selection_lost = true;
            }
            self.after_recheck = None;
        } else {
            self.selected = coins.first().cloned();
        }
        self.coins = Some(coins);
    }

    pub(crate) fn on_draft(&mut self, ask: u64, result: &Result<RegistrationDraft, CoreError>) {
        if self.draft_ask != Some(ask) {
            return;
        }
        self.draft_ask = None;
        match result {
            Ok(draft) => {
                self.draft = Some(draft.clone());
                self.draft_error = None;
            }
            Err(error) => {
                self.draft = None;
                self.draft_error = Some(error.clone());
            }
        }
    }

    fn request_preview(&mut self, terms: RegistrationTerms) -> Command {
        let ask = self.ask();
        self.preview_terms = Some(terms.clone());
        self.preview_ask = Some(ask);
        self.preview_error = None;
        Command::PreviewRegistration { ask, terms }
    }

    // Before a ticket arrives, dropping the ask is enough. A late answer must
    // never cancel a newer plan or change the password pause.
    fn abandon_preview_request(&mut self) {
        self.preview_ask = None;
        self.preview_terms = None;
        self.preview_error = None;
    }

    fn back_to_keys(&mut self, ctx: &egui::Context) {
        self.hide_secret(ctx);
        self.abandon_preview_request();
        self.step = Some(Step::Keys);
    }

    fn service_address_changed(&mut self) {
        self.abandon_preview_request();
        self.address_error = None;
    }

    fn cancel_preview(&mut self, cx: &mut Ctx) {
        if let Some(preview) = self.preview.take() {
            cx.send(Command::CancelRegistrationPreview {
                ticket: preview.ticket,
            });
        }
        self.abandon_preview_request();
        self.review_password.forget();
        self.submit_error = None;
    }

    fn edit_to(&mut self, step: Step, cx: &mut Ctx) {
        self.cancel_preview(cx);
        self.resending = false;
        self.status_error = None;
        match step {
            Step::Collateral => {
                self.method = None;
                self.request = None;
                self.requested_selection = None;
                self.after_recheck = None;
            }
            Step::Type => {
                self.draft_error = None;
            }
            _ => {}
        }
        self.step = Some(step);
    }

    fn hide_secret(&mut self, ctx: &egui::Context) {
        if self.bls.hide() {
            crate::clipboard::wipe_secret_now(ctx);
        }
        self.secret_ask = None;
    }

    pub(crate) fn on_preview(&mut self, ask: u64, result: &Result<RegistrationPreview, CoreError>) {
        if self.preview_ask != Some(ask) {
            return;
        }
        self.preview_ask = None;
        match result {
            Ok(preview) => {
                self.preview = Some(preview.clone());
                self.preview_error = None;
                // A refreshed preview must not clear the failed attempt or its pause.
                if self.step != Some(Step::Review) {
                    self.review_password.forget();
                    self.submit_error = None;
                }
                self.resending = false;
                self.step = Some(Step::Review);
            }
            Err(error) => {
                self.preview_error = Some(error.clone());
                self.step = Some(Step::Service);
            }
        }
    }

    pub(crate) fn on_transfer(
        &mut self,
        ask: u64,
        result: &Result<RegistrationTransfer, CoreError>,
    ) {
        if self.transfer_ask != Some(ask) {
            return;
        }
        self.transfer_ask = None;
        match result {
            Ok(transfer) => {
                self.transfer_error = None;
                self.transfer_txid = Some(transfer.txid.clone());
                self.transfer_outpoint = transfer.outpoint.clone();
                self.transfer_password.on_ok();
                self.transfer_checking = false;
                self.step = Some(if transfer.outpoint.is_some() {
                    Step::TransferConfirmed
                } else {
                    Step::TransferPending
                });
            }
            Err(error) => {
                if !self.transfer_password.on_error(error) {
                    self.transfer_error = Some(error.clone());
                }
            }
        }
    }

    pub(crate) fn on_transfer_checked(
        &mut self,
        ask: u64,
        txid: &str,
        result: &Result<RegistrationTransferState, CoreError>,
    ) {
        if self.transfer_check_ask != Some(ask) {
            return;
        }
        self.transfer_check_ask = None;
        self.transfer_checking = false;
        if self.transfer_txid.as_deref() != Some(txid) {
            return;
        }
        match result {
            Ok(RegistrationTransferState::Pending) => {
                self.transfer_error = None;
            }
            Ok(RegistrationTransferState::Confirmed { outpoint }) => {
                self.transfer_outpoint = Some(outpoint.clone());
                self.transfer_error = None;
                self.step = Some(Step::TransferConfirmed);
            }
            Ok(RegistrationTransferState::NotFound) => {
                self.transfer_error =
                    Some(CoreError::NotAvailable(tr!("Transaction not found").into()));
            }
            Err(error) => {
                self.transfer_error = Some(error.clone());
            }
        }
    }

    pub(crate) fn on_submitted(
        &mut self,
        ask: u64,
        result: &Result<RegistrationSubmitResult, CoreError>,
    ) {
        if self.submit_ask != Some(ask) {
            return;
        }
        self.submit_ask = None;
        let kind = self
            .kind
            .or(self.pending_kind)
            .unwrap_or(MasternodeKind::Regular);
        self.pending_kind = Some(kind);
        match result {
            Ok(RegistrationSubmitResult::Sent { id }) => {
                self.pending_id = Some(id.clone());
                self.finish_pending();
                self.step = Some(Step::Waiting);
            }
            Ok(RegistrationSubmitResult::Unknown { id }) => {
                self.pending_id = Some(id.clone());
                self.finish_pending();
                self.step = Some(Step::Unknown);
            }
            Ok(RegistrationSubmitResult::Rejected { reason }) => {
                self.pending_id = None;
                self.rejection_reason = Some(reason.clone());
                self.preview = None;
                self.preview_terms = None;
                self.review_password.on_ok();
                self.submit_error = None;
                self.resending = false;
                self.step = Some(Step::Rejected);
            }
            Err(error) => {
                if !self.review_password.on_error(error) {
                    self.submit_error = Some(error.clone());
                }
                if !self.resending {
                    self.preview = None;
                    if let Some(terms) = self.preview_terms.take() {
                        let command = self.request_preview(terms);
                        self.outbox.push(command);
                    }
                }
            }
        }
    }

    fn finish_pending(&mut self) {
        let service = self
            .preview
            .as_ref()
            .map(|p| p.service.clone())
            .or_else(|| (!self.service.trim().is_empty()).then(|| self.service.trim().to_owned()));
        self.pending_service = service.or_else(|| self.pending_service.take());
        let collateral = self
            .preview
            .as_ref()
            .and_then(|p| p.collateral_outpoint.clone())
            .or_else(|| match self.method {
                Some(RegistrationCollateralMethod::Existing) => self.selected.clone(),
                Some(RegistrationCollateralMethod::Transfer) => self.transfer_outpoint.clone(),
                _ => None,
            })
            .or_else(|| self.pending_collateral.take());
        self.pending_collateral = collateral;
        self.preview = None;
        self.preview_terms = None;
        self.review_password.on_ok();
        self.submit_error = None;
        self.resending = false;
    }

    pub(crate) fn on_status(
        &mut self,
        ask: u64,
        id: &str,
        result: &Result<RegistrationStatus, CoreError>,
    ) {
        if self.status_ask != Some(ask) {
            return;
        }
        self.status_ask = None;
        self.checking = false;
        if self.pending_id.as_deref() != Some(id) {
            return;
        }
        match result {
            Ok(RegistrationStatus::Pending) => {
                self.status_error = None;
                self.step = Some(Step::Waiting);
            }
            Ok(RegistrationStatus::Confirmed) => {
                self.status_error = None;
                self.step = Some(Step::Success);
            }
            Ok(RegistrationStatus::NotFound) => {
                self.status_error = None;
                self.resending = false;
                self.step = Some(Step::NotFound);
            }
            Ok(RegistrationStatus::Rejected { reason }) => {
                self.status_error = None;
                self.pending_id = None;
                self.rejection_reason = Some(reason.clone());
                self.step = Some(Step::Rejected);
            }
            Err(error) => {
                self.status_error = Some(error.clone());
            }
        }
    }

    pub(crate) fn on_secret(
        &mut self,
        ask: u64,
        result: &Result<evolite_api::registration::OperatorSecret, CoreError>,
    ) {
        if self.secret_ask != Some(ask) {
            return;
        }
        self.secret_ask = None;
        match result {
            Ok(secret) => {
                self.bls
                    .on_revealed(Zeroizing::new(secret.expose().to_owned()), Instant::now());
            }
            Err(error) => {
                self.bls.on_refused(error.clone());
            }
        }
    }

    fn send_status_check(&mut self, cx: &mut Ctx) {
        if self.status_ask.is_some() {
            return;
        }
        let Some(id) = self.pending_id.clone() else {
            return;
        };
        let ask = self.ask();
        self.status_ask = Some(ask);
        self.checking = true;
        self.status_error = None;
        cx.send(Command::CheckRegistrationStatus { ask, id });
    }

    fn send_transfer_check(&mut self, cx: &mut Ctx) {
        if self.transfer_check_ask.is_some() {
            return;
        }
        let Some(txid) = self.transfer_txid.clone() else {
            return;
        };
        let ask = self.ask();
        self.transfer_check_ask = Some(ask);
        self.transfer_checking = true;
        self.transfer_error = None;
        cx.send(Command::CheckRegistrationTransfer { ask, txid });
    }

    fn build_terms(&self) -> Option<RegistrationTerms> {
        let kind = self.kind?;
        let method = self.method?;
        let collateral = match method {
            RegistrationCollateralMethod::Existing => Some(self.selected.clone()?),
            RegistrationCollateralMethod::Transfer => Some(self.transfer_txid.clone()?),
            RegistrationCollateralMethod::Internal => None,
        };
        let operator = if self.separate {
            Some(self.operator_key.trim().to_ascii_lowercase())
        } else {
            None
        };
        Some(RegistrationTerms {
            kind,
            method,
            collateral,
            service: self.service.trim().to_owned(),
            payout_address: None,
            operator,
            operator_reward: DEFAULT_OPERATOR_REWARD,
        })
    }

    fn tick(&mut self, ui: &mut Ui, cx: &mut Ctx) {
        let ctx = ui.ctx().clone();
        if self.wipe_requested {
            self.wipe_requested = false;
            crate::clipboard::wipe_secret_now(&ctx);
        }
        if self.step != Some(Step::Service) && self.bls.phase() != r6::Phase::Hidden {
            self.hide_secret(&ctx);
        }
        let now = Instant::now();
        if self.bls.tick(now) {
            crate::clipboard::wipe_secret_now(&ctx);
        }
        if self.bls.visible() {
            crate::capture::keep_out();
            ctx.request_repaint_after(Duration::from_secs(1));
        }
        let outbox = std::mem::take(&mut self.outbox);
        for command in outbox {
            cx.send(command);
        }
        let Some(step) = self.step else {
            return;
        };
        let needs_draft = matches!(
            step,
            Step::Collateral
                | Step::Existing
                | Step::Transfer
                | Step::Internal
                | Step::Keys
                | Step::Service
                | Step::Review
        );
        if needs_draft
            && self.draft.is_none()
            && self.draft_ask.is_none()
            && self.draft_error.is_none()
            && self.pending_id.is_none()
            && !self.resending
            && let Some(kind) = self.kind
        {
            let command = self.start_draft(kind);
            cx.send(command);
        }
        if step == Step::Existing
            && self.draft.is_some()
            && self.request.is_none()
            && self.coins.is_none()
            && self.failure.is_none()
            && let Some(kind) = self.kind
        {
            let command = self.query(kind, false);
            cx.send(command);
        }
        let sync = cx.snap.sync.stage;
        let moved = crate::screens::workshop::sync_moved(&mut self.sync_seen, sync);
        let answer = self.retry_answer();
        let frame_now = ui.input(|i| i.time);
        if crate::screens::workshop::retry_not_synced(ui, frame_now, answer, moved, &mut self.retry)
            && let Some(kind) = self.kind
        {
            let command = self.query(kind, false);
            cx.send(command);
        }
        if self.failure == Some(LookupFailure::Resolving)
            && self.request.is_none()
            && self.kind.is_some()
        {
            match self.resolving_retry(now) {
                Some(command) => cx.send(command),
                None if self.failure == Some(LookupFailure::Resolving) => {
                    ctx.request_repaint_after(Duration::from_secs(1));
                }
                None => {}
            }
        }
    }

    fn resolving_retry(&mut self, now: Instant) -> Option<Command> {
        if self.failure != Some(LookupFailure::Resolving) || self.request.is_some() {
            return None;
        }
        let kind = self.kind?;
        if self.retry_at.is_some_and(|at| now < at) {
            return None;
        }
        if self.resolving_retries >= 5 {
            self.failure = Some(LookupFailure::Unverified);
            self.retry_at = None;
            return None;
        }
        self.resolving_retries += 1;
        Some(self.query(kind, false))
    }

    pub(crate) fn dialog(&mut self, ui: &mut Ui, a: &mut Assets, cx: &mut Ctx) {
        if !evolite_api::features::on(
            evolite_api::features::Feature::MasternodeRegistration,
            cx.network(),
        ) {
            let wipe = self.leave();
            self.wipe_requested = wipe;
            if self.wipe_requested {
                self.wipe_requested = false;
                crate::clipboard::wipe_secret_now(ui.ctx());
            }
            return;
        }
        if self.wipe_requested {
            self.wipe_requested = false;
            crate::clipboard::wipe_secret_now(ui.ctx());
        }
        if self.step.is_none() {
            return;
        }
        self.view(ui, a, cx);
    }

    /// Whether the screen shows the wait-for-sync line: the lookup said «not synced» and
    /// the wallet has not shown its sync as done yet. Once it says done, a «not synced» answer
    /// keeps the screen checking and is asked again, never shown as a sync request.
    fn waits_for_sync(&self, sync_done: bool) -> bool {
        self.failure == Some(LookupFailure::Sync) && !sync_done
    }

    fn retry_answer(&self) -> Option<bool> {
        if self.request.is_some() || self.step != Some(Step::Existing) {
            None
        } else {
            Some(self.failure == Some(LookupFailure::Sync))
        }
    }

    pub(crate) fn view(&mut self, ui: &mut Ui, a: &mut Assets, cx: &mut Ctx) {
        self.tick(ui, cx);
        let Some(step) = self.step else {
            return;
        };
        let kind = self
            .kind
            .or(self.pending_kind)
            .unwrap_or(MasternodeKind::Regular);
        let (title, sub) = match step {
            Step::Type => (tr!("Node type"), tr!("Step 1 of 5")),
            Step::Collateral => (tr!("Collateral method"), tr!("Step 2 of 5")),
            Step::Existing => (tr!("Confirmed collateral"), tr!("Step 2 of 5")),
            Step::Transfer => (tr!("Transfer to my address"), tr!("Step 2 of 5")),
            Step::TransferPending => (
                tr!("Waiting for collateral confirmation"),
                tr!("Step 2 of 5"),
            ),
            Step::TransferConfirmed => (tr!("Collateral confirmed"), tr!("Step 2 of 5")),
            Step::Internal => (tr!("Collateral at registration"), tr!("Step 2 of 5")),
            Step::Keys => (tr!("Keys"), tr!("Step 3 of 5")),
            Step::Service => (tr!("Operator service"), tr!("Step 4 of 5")),
            Step::Review => (tr!("Review before signing"), tr!("Step 5 of 5")),
            Step::Waiting => (
                tr!("Sending registration"),
                tr!("Step 5 of 5 · Waiting for the network"),
            ),
            Step::Unknown => (
                tr!("Outcome unknown"),
                tr!("Step 5 of 5 · No answer from the network"),
            ),
            Step::NotFound => (tr!("Transaction not found"), tr!("Step 5 of 5")),
            Step::Rejected => (tr!("Registration rejected"), tr!("Step 5 of 5")),
            Step::Success => (tr!("Registration"), tr!("Step 5 of 5")),
        };
        let title = title.to_owned();
        let sub = sub.to_owned();
        let closed = Dialog::titled("masternode-registration", "masternode", &title, 540.0)
            .under(&sub)
            .show(ui, a, |ui, a, part| match part {
                Part::Middle => {
                    self.middle(ui, a, cx, step, kind);
                    false
                }
                Part::Footer => self.footer(ui, a, cx, step, kind),
                Part::Summary => false,
            });
        if closed {
            self.cancel_preview(cx);
            let wipe = self.leave();
            self.wipe_requested = wipe;
            if self.wipe_requested {
                self.wipe_requested = false;
                crate::clipboard::wipe_secret_now(ui.ctx());
            }
        }
    }

    fn middle(
        &mut self,
        ui: &mut Ui,
        a: &mut Assets,
        cx: &mut Ctx,
        step: Step,
        kind: MasternodeKind,
    ) {
        let ink = a.p.ink;
        let line = |ui: &mut Ui, text: &str| {
            ui.add(para(text, 14.0, Weight::Regular, ink));
        };
        let amount = amount_text(kind);
        match step {
            Step::Type => {
                line(
                    ui,
                    tr!(
                        "The wallet registers the node on the network. Set up the server yourself. The collateral stays in your wallet."
                    ),
                );
                ui.add_space(12.0);
                line(ui, tr!("Node type and required collateral"));
                for (choice, label, detail) in [
                    (
                        MasternodeKind::Regular,
                        kind_amount(MasternodeKind::Regular),
                        tr!("Classic Dash network node"),
                    ),
                    (
                        MasternodeKind::Evonode,
                        kind_amount(MasternodeKind::Evonode),
                        tr!("Node for the Dash and Platform network"),
                    ),
                ] {
                    if choice_row(ui, a, "masternode", &label, detail, Some(kind == choice))
                        .clicked()
                    {
                        self.kind = Some(choice);
                    }
                }
            }
            Step::Collateral => self.method_page(ui, a, kind, amount, cx),
            Step::Existing => self.existing_page(ui, a, kind, amount, cx),
            Step::Transfer => self.transfer_page(ui, a, kind, amount, cx),
            Step::TransferPending => self.transfer_pending_page(ui, a),
            Step::TransferConfirmed => self.transfer_confirmed_page(ui, a),
            Step::Internal => {
                line(ui, &kind_amount(kind));
                line(
                    ui,
                    tr!(
                        "At registration the wallet will create the collateral and protect it from ordinary payments."
                    ),
                );
                line(
                    ui,
                    tr!(
                        "No funds have been spent. Registration and server setup are separate steps."
                    ),
                );
                if self.draft.is_none() && self.draft_error.is_none() {
                    self.preparing_line(ui, a);
                }
            }
            Step::Keys => self.keys_page(ui, a),
            Step::Service => self.service_page(ui, a),
            Step::Review => self.review_page(ui, a, cx, kind),
            Step::Waiting => self.waiting_page(ui, a, kind),
            Step::Unknown => self.unknown_page(ui, a, kind),
            Step::NotFound => self.not_found_page(ui, a),
            Step::Rejected => self.rejected_page(ui, a),
            Step::Success => self.success_page(ui, a, kind),
        }
    }

    fn preparing_line(&mut self, ui: &mut Ui, a: &mut Assets) {
        let p = a.p;
        ui.horizontal(|ui| {
            ui.add(egui::Spinner::new().size(14.0).color(p.muted));
            ui.add(para(
                tr!("Preparing the registration…"),
                13.0,
                Weight::Regular,
                p.muted,
            ));
        });
    }

    fn draft_failure(&mut self, ui: &mut Ui, a: &mut Assets, cx: &mut Ctx) {
        let p = a.p;
        if let Some(error) = self.draft_error.clone() {
            ui.add(danger_para(&p, &crate::text::error_text(&error), 12.0));
            if button(ui, a, tr!("Try again"), ButtonKind::Ghost, None).clicked()
                && let Some(kind) = self.kind
            {
                let command = self.start_draft(kind);
                cx.send(command);
            }
        } else if self.draft.is_none() {
            self.preparing_line(ui, a);
        }
    }

    fn method_page(
        &mut self,
        ui: &mut Ui,
        a: &mut Assets,
        kind: MasternodeKind,
        amount: &str,
        cx: &mut Ctx,
    ) {
        let ink = a.p.ink;
        let line = |ui: &mut Ui, text: &str| {
            ui.add(para(text, 14.0, Weight::Regular, ink));
        };
        line(
            ui,
            &format!(
                tr!("Required collateral: {}. After verification it stays in your wallet."),
                amount
            ),
        );
        self.draft_failure(ui, a, cx);
        if choice_row(
            ui,
            a,
            "wallet",
            tr!("Choose existing collateral"),
            tr!("Confirmed collateral"),
            None,
        )
        .clicked()
        {
            self.step = Some(Step::Existing);
            self.coins = None;
            self.failure = None;
            self.request = None;
            self.selection_lost = false;
            self.resolving_retries = 0;
            self.retry_at = None;
            if let Some(kind) = self.kind {
                let command = self.query(kind, false);
                cx.send(command);
            }
        }
        if choice_row(
            ui,
            a,
            "send",
            tr!("Transfer to myself"),
            tr!("Create separate collateral at my own address"),
            None,
        )
        .clicked()
        {
            self.step = Some(Step::Transfer);
            self.transfer_error = None;
            self.transfer_password.forget();
        }
        if choice_row(
            ui,
            a,
            "masternode",
            tr!("Include collateral in registration"),
            tr!("One transaction instead of a separate transfer"),
            None,
        )
        .clicked()
        {
            self.step = Some(Step::Internal);
        }
        let _ = kind;
    }

    fn existing_page(
        &mut self,
        ui: &mut Ui,
        a: &mut Assets,
        kind: MasternodeKind,
        amount: &str,
        cx: &mut Ctx,
    ) {
        let p = a.p;
        let line = |ui: &mut Ui, text: &str| {
            ui.add(para(text, 14.0, Weight::Regular, p.ink));
        };
        line(ui, &kind_amount(kind));
        let sync_done = cx.snap.sync.stage == SyncStage::Done;
        self.draft_failure(ui, a, cx);
        if self.selection_lost {
            line(
                ui,
                tr!("The selected collateral is no longer available. Choose again."),
            );
        }
        match self.coins.as_deref() {
            None if self.waits_for_sync(sync_done) => line(
                ui,
                tr!("Wait for the wallet and masternode list to sync, then check again."),
            ),
            None if self.failure == Some(LookupFailure::Unverified) => line(
                ui,
                tr!("The wallet has insufficient data to verify collateral availability."),
            ),
            None => {
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new().size(14.0).color(p.muted));
                    ui.add(para(
                        tr!("Checking collateral…"),
                        14.0,
                        Weight::Regular,
                        p.ink,
                    ));
                });
            }
            Some([]) => {
                line(
                    ui,
                    tr!("There are no confirmed free receipts of this amount yet."),
                );
                line(ui, tr!("Choose another method or check the list later."));
            }
            Some(ids) => {
                line(
                    ui,
                    &format!(
                        tr!("Choose a confirmed collateral. The amount must be exactly {}."),
                        amount
                    ),
                );
                line(ui, tr!("Available receipt · confirmed"));
                line(
                    ui,
                    tr!(
                        "After registration the collateral will be protected from ordinary payments."
                    ),
                );
                for id in ids {
                    let selected = self.selected.as_ref() == Some(id);
                    if ui
                        .add_enabled_ui(
                            self.request.is_none() && self.after_recheck.is_none(),
                            |ui| outpoint_card(ui, a, id, selected, kind),
                        )
                        .inner
                        .clicked()
                    {
                        self.selected = Some(id.clone());
                    }
                }
            }
        }
    }

    fn transfer_page(
        &mut self,
        ui: &mut Ui,
        a: &mut Assets,
        kind: MasternodeKind,
        amount: &str,
        cx: &mut Ctx,
    ) {
        let p = a.p;
        let line = |ui: &mut Ui, text: &str| {
            ui.add(para(text, 14.0, Weight::Regular, p.ink));
        };
        line(ui, &kind_amount(kind));
        line(
            ui,
            &format!(
                tr!(
                    "The wallet will send exactly {} from your balance to a fresh collateral address. You can continue after the transfer is confirmed."
                ),
                amount
            ),
        );
        self.draft_failure(ui, a, cx);
        if let Some(draft) = self.draft.clone() {
            ui.add_space(6.0);
            id_block(
                ui,
                a,
                tr!("New collateral address"),
                &draft.collateral_address,
            );
            ui.add(
                para(
                    tr!("Created automatically for this collateral. Click the icon to copy the address."),
                    12.0,
                    Weight::Regular,
                    p.muted,
                )
                .line_height(16.0),
            );
            ui.add_space(6.0);
            kv_row_fit(
                ui,
                &p,
                tr!("Collateral amount"),
                amount,
                mono(13.0, Weight::Medium),
            );
            line(ui, tr!("Fixed amount"));
            line(ui, tr!("will be charged from the wallet balance"));
            ui.add_space(4.0);
            line(
                ui,
                tr!("After registration the collateral will be protected from ordinary payments."),
            );
            ui.add_space(4.0);
            line(ui, tr!("After signing, the transfer cannot be cancelled."));
            ui.add_space(6.0);
            if let Some(error) = self.transfer_error.clone() {
                ui.add(danger_para(&p, &crate::text::error_text(&error), 12.0));
            }
            if self.transfer_ask.is_some() {
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new().size(14.0).color(p.muted));
                    ui.add(para(
                        tr!("Signing and sending…"),
                        13.0,
                        Weight::Regular,
                        p.muted,
                    ));
                });
            }
        }
    }

    fn transfer_pending_page(&mut self, ui: &mut Ui, a: &mut Assets) {
        let p = a.p;
        let line = |ui: &mut Ui, text: &str| {
            ui.add(para(text, 14.0, Weight::Regular, p.ink));
        };
        ui.horizontal(|ui| {
            ui.add(egui::Spinner::new().size(16.0).color(p.muted));
            ui.add(para(
                tr!("Waiting for confirmation of the transfer to the new address."),
                14.0,
                Weight::SemiBold,
                p.ink,
            ));
        });
        line(
            ui,
            tr!("Continue the registration after the transfer is confirmed."),
        );
        if let Some(txid) = self.transfer_txid.clone() {
            id_block(ui, a, tr!("Transfer ID"), &txid);
        }
        if let Some(error) = self.transfer_error.clone() {
            ui.add(danger_para(&p, &crate::text::error_text(&error), 12.0));
        }
        info_notice(
            ui,
            a,
            tr!(
                "You can minimize the window — the transfer and the registration draft will be kept. You can continue after confirmation."
            ),
        );
    }

    fn transfer_confirmed_page(&mut self, ui: &mut Ui, a: &mut Assets) {
        confirmed_notice(
            ui,
            a,
            tr!(
                "The collateral is confirmed and ready for registration. The coin is protected from ordinary payments."
            ),
        );
        if let Some(outpoint) = self.transfer_outpoint.clone() {
            ui.add_space(4.0);
            id_block(ui, a, tr!("Collateral"), &outpoint);
        }
        ui.add_space(4.0);
        if let Some(txid) = self.transfer_txid.clone() {
            id_block(ui, a, tr!("Transfer ID"), &txid);
        }
    }

    fn keys_page(&mut self, ui: &mut Ui, a: &mut Assets) {
        let p = a.p;
        let line = |ui: &mut Ui, text: &str| {
            ui.add(para(text, 14.0, Weight::Regular, p.ink));
        };
        line(
            ui,
            tr!("Prepare the server details and keys. The node has not been registered yet."),
        );
        line(
            ui,
            tr!(
                "Public owner key, voting key and payout address are derived from your phrase. Secret keys are not shown."
            ),
        );
        let Some(draft) = self.draft.clone() else {
            return;
        };
        ui.add_space(6.0);
        id_block(ui, a, tr!("Owner public key"), &draft.owner);
        id_block(ui, a, tr!("Voting public key"), &draft.voting);
        id_block(ui, a, tr!("Payout address"), &draft.payout_address);
        ui.add_space(4.0);
        line(
            ui,
            tr!(
                "The operator key (BLS) will be added on the “Service” step — it relates to the server only."
            ),
        );
        ui.add_space(4.0);
        if text_action(ui, a, "chevron-down", tr!("Advanced: key source")).clicked() {
            self.advanced_keys = !self.advanced_keys;
        }
        if self.advanced_keys {
            line(
                ui,
                tr!(
                    "By default the keys and the payout address come from the phrase, one index per key."
                ),
            );
        }
    }

    fn service_page(&mut self, ui: &mut Ui, a: &mut Assets) {
        let p = a.p;
        let line = |ui: &mut Ui, text: &str| {
            ui.add(para(text, 14.0, Weight::Regular, p.ink));
        };
        line(
            ui,
            tr!(
                "Specify who starts the server and its address. The wallet does not sign the operator's actions."
            ),
        );
        let self_clicked = choice_row(
            ui,
            a,
            "masternode",
            tr!("I start the server myself"),
            tr!(
                "The wallet will show the operator secret (BLS) for your server after the password."
            ),
            Some(!self.separate),
        )
        .clicked();
        if self_clicked && self.separate {
            self.abandon_preview_request();
            self.separate = false;
            self.operator_error = None;
        }
        let sep_clicked = choice_row(
            ui,
            a,
            "key",
            tr!("The operator runs the server"),
            tr!("Enter the operator's public BLS key and the address the operator gave you."),
            Some(self.separate),
        )
        .clicked();
        if sep_clicked && !self.separate {
            self.abandon_preview_request();
            self.separate = true;
            if self.bls.hide() {
                crate::clipboard::wipe_secret_now(ui.ctx());
            }
            self.secret_ask = None;
            self.operator_error = None;
        }
        ui.add_space(6.0);
        field_label(ui, &p, tr!("Server address · IP:port"));
        if text_field(
            ui,
            &p,
            "registration-service",
            &mut self.service,
            tr!("Only IP:port. Example: 203.0.113.7:19999."),
            FieldKind::Text,
            |_| {},
        )
        .changed()
        {
            self.service_address_changed();
        }
        if let Some(error) = self.address_error {
            ui.add(danger_para(&p, error, 12.0));
        }
        ui.add_space(6.0);
        if !self.separate {
            field_label(ui, &p, tr!("Operator secret (BLS) · only for your server"));
            self.bls_section(ui, a);
        } else {
            field_label(ui, &p, tr!("Operator public key (BLS)"));
            let changed = text_field(
                ui,
                &p,
                "registration-operator-key",
                &mut self.operator_key,
                tr!("Enter the operator public key (BLS)"),
                FieldKind::Text,
                |_| {},
            )
            .changed();
            if changed {
                self.abandon_preview_request();
                self.operator_error = None;
                let trimmed = self.operator_key.trim();
                if hex_of_len(trimmed, 64) {
                    self.operator_key.clear();
                    self.operator_error = Some(tr!(
                        "This is a private key. Do not paste it into the wallet — it must stay on the server. Enter the operator public key (BLS)."
                    ));
                    ui.memory_mut(|m| {
                        m.request_focus(ui.make_persistent_id("registration-operator-key"))
                    });
                }
            }
            if let Some(error) = self.operator_error {
                ui.add(danger_para(&p, error, 12.0));
            }
            ui.add_space(4.0);
            line(ui, tr!("The wallet does not sign the operator's actions."));
        }
        if let Some(error) = self.preview_error.clone() {
            ui.add_space(4.0);
            ui.add(danger_para(&p, &crate::text::error_text(&error), 12.0));
        }
        if self.preview_ask.is_some() {
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(14.0).color(p.muted));
                ui.add(para(
                    tr!("Preparing the registration…"),
                    13.0,
                    Weight::Regular,
                    p.muted,
                ));
            });
        }
    }

    fn bls_section(&mut self, ui: &mut Ui, a: &mut Assets) {
        let p = a.p;
        let line = |ui: &mut Ui, text: &str| {
            ui.add(para(text, 13.0, Weight::Regular, p.muted).line_height(18.0));
        };
        match self.bls.phase() {
            r6::Phase::Hidden => {
                line(
                    ui,
                    tr!("Showing and copying only with the wallet password."),
                );
                ui.horizontal(|ui| {
                    let (rect, _) = ui.allocate_exact_size(vec2(120.0, 32.0), Sense::hover());
                    let _ = rect;
                    ui.add(para("••••••••••••", 14.0, Weight::Medium, p.muted));
                    if button(ui, a, tr!("Show secret"), ButtonKind::Secondary, None).clicked() {
                        self.abandon_preview_request();
                        self.bls.ask_password();
                    }
                });
            }
            r6::Phase::AskPassword | r6::Phase::Waiting => {
                line(
                    ui,
                    tr!("Enter the wallet password to show the operator secret (BLS)."),
                );
            }
            r6::Phase::Shown => {
                crate::capture::keep_out();
                if let Some(secret) = self.bls.secret() {
                    let text = secret.to_owned();
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(&text)
                                .font(mono(13.0, Weight::Medium))
                                .color(p.text),
                        )
                        .selectable(false)
                        .wrap(),
                    );
                }
                ui.add_space(4.0);
                line(
                    ui,
                    tr!(
                        "The screen is protected from capture · the secret is not written to the log or history. If you leave the step or close the window, the secret is hidden and the clipboard is cleared at once."
                    ),
                );
                let secs = self.bls.left(Instant::now()).as_secs();
                ui.add(
                    para(
                        &format!(
                            tr!(
                                "The secret will hide in {} · the clipboard will be cleared with it"
                            ),
                            crate::format::countdown(secs)
                        ),
                        13.0,
                        Weight::Medium,
                        p.ink,
                    )
                    .line_height(18.0),
                );
                button_row(ui, |ui| {
                    if button(ui, a, tr!("Hide now"), ButtonKind::Secondary, None).clicked() {
                        self.hide_secret(ui.ctx());
                    }
                    let label = if self.bls.copied() {
                        tr!("Copied")
                    } else {
                        tr!("Copy secret")
                    };
                    if button(ui, a, label, ButtonKind::Primary, None).clicked()
                        && let Some(copy) = self.bls.copy()
                    {
                        crate::clipboard::copy_secret(ui.ctx(), copy);
                    }
                });
                line(
                    ui,
                    tr!("The full secret is copied. Do not paste it into chats or forward it."),
                );
            }
        }
    }

    fn summary_section(
        &self,
        ui: &mut Ui,
        a: &mut Assets,
        title: &str,
        edit: Step,
        go_edit: &mut Option<Step>,
    ) {
        let p = a.p;
        ui.horizontal(|ui| {
            ui.add(para(title, 13.0, Weight::SemiBold, p.ink));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if self.submit_ask.is_none() && text_action(ui, a, "edit", tr!("Edit")).clicked() {
                    *go_edit = Some(edit);
                }
            });
        });
        ui.spacing_mut().item_spacing.y = 4.0;
    }

    #[allow(clippy::too_many_lines, reason = "one review step layout")]
    fn review_page(&mut self, ui: &mut Ui, a: &mut Assets, cx: &mut Ctx, kind: MasternodeKind) {
        let p = a.p;
        let mut go_edit: Option<Step> = None;
        if self.resending {
            ui.add(para(
                tr!(
                    "“Send again” returns to the review step with the saved details — the password will be needed again."
                ),
                13.0,
                Weight::Regular,
                p.ink,
            ));
            ui.add_space(6.0);
            kv_row_fit(
                ui,
                &p,
                tr!("Type"),
                &kind_amount(self.kind.or(self.pending_kind).unwrap_or(kind)),
                mono(13.0, Weight::Medium),
            );
            if let Some(service) = self.pending_service.clone() {
                kv_row_fit(ui, &p, tr!("Service"), &service, mono(13.0, Weight::Medium));
            }
            if let Some(collateral) = self.pending_collateral.clone() {
                kv_row_fit(
                    ui,
                    &p,
                    tr!("Collateral"),
                    &collateral,
                    mono(13.0, Weight::Medium),
                );
            }
        } else if let Some(preview) = self.preview.clone() {
            ui.add(para(
                tr!("Check the details before signing."),
                14.0,
                Weight::Regular,
                p.ink,
            ));
            ui.add_space(6.0);
            self.summary_section(ui, a, tr!("Type"), Step::Type, &mut go_edit);
            kv_row_fit(
                ui,
                &p,
                tr!("Type"),
                &kind_amount(preview.kind),
                mono(13.0, Weight::Medium),
            );
            ui.add_space(6.0);
            self.summary_section(ui, a, tr!("Collateral"), Step::Collateral, &mut go_edit);
            let method = match preview.method {
                RegistrationCollateralMethod::Existing => tr!("Confirmed collateral"),
                RegistrationCollateralMethod::Transfer => tr!("Transfer to my address"),
                RegistrationCollateralMethod::Internal => tr!("Collateral at registration"),
            };
            kv_row_fit(
                ui,
                &p,
                tr!("Collateral method"),
                method,
                mono(13.0, Weight::Medium),
            );
            match preview.collateral_outpoint.clone() {
                Some(outpoint) => {
                    kv_row_fit(
                        ui,
                        &p,
                        tr!("Collateral"),
                        &outpoint,
                        mono(13.0, Weight::Medium),
                    );
                }
                None if preview.method == RegistrationCollateralMethod::Internal => {
                    ui.add(para(
                        tr!("The collateral is included in the registration transaction."),
                        13.0,
                        Weight::Regular,
                        p.ink,
                    ));
                }
                None => {
                    ui.add(para(
                        tr!("Waiting for collateral confirmation"),
                        13.0,
                        Weight::Regular,
                        p.muted,
                    ));
                }
            }
            ui.add_space(6.0);
            self.summary_section(ui, a, tr!("Keys"), Step::Keys, &mut go_edit);
            kv_row_fit(
                ui,
                &p,
                tr!("Owner public key"),
                &hex(&preview.owner),
                mono(12.0, Weight::Medium),
            );
            kv_row_fit(
                ui,
                &p,
                tr!("Voting public key"),
                &hex(&preview.voting),
                mono(12.0, Weight::Medium),
            );
            kv_row_fit(
                ui,
                &p,
                tr!("Payout address"),
                &preview.payout_address,
                mono(12.0, Weight::Medium),
            );
            if let Some(node) = &preview.platform_node_id {
                kv_row_fit(
                    ui,
                    &p,
                    tr!("Platform node ID"),
                    node,
                    mono(12.0, Weight::Medium),
                );
            }
            ui.add_space(6.0);
            self.summary_section(ui, a, tr!("Operator key"), Step::Service, &mut go_edit);
            let separate = self.separate || preview.operator != self.draft_operator();
            let source = if separate {
                tr!("Separate operator")
            } else {
                tr!("Own server")
            };
            ui.add(para(source, 13.0, Weight::Regular, p.muted));
            id_block(ui, a, tr!("Operator public key (BLS)"), &preview.operator);
            kv_row_fit(
                ui,
                &p,
                tr!("Operator reward"),
                &crate::text::hidden_or(operator_reward_text(preview.operator_reward)),
                mono(13.0, Weight::Medium),
            );
            ui.add_space(6.0);
            self.summary_section(ui, a, tr!("Service"), Step::Service, &mut go_edit);
            kv_row_fit(
                ui,
                &p,
                tr!("Server address · IP:port"),
                &preview.service,
                mono(13.0, Weight::Medium),
            );
            if let Some((p2p, http)) = preview.platform_ports {
                kv_row_fit(
                    ui,
                    &p,
                    tr!("Platform ports (P2P / HTTP)"),
                    &format!("{p2p} / {http}"),
                    mono(13.0, Weight::Medium),
                );
            }
            ui.add_space(6.0);
            kv_row_fit(
                ui,
                &p,
                tr!("Network fee"),
                &crate::format::balance(preview.fee_duffs),
                mono(13.0, Weight::Medium),
            );
        } else {
            ui.add(para(
                tr!("Preparing the registration…"),
                14.0,
                Weight::Regular,
                p.ink,
            ));
        }
        if let Some(step) = go_edit {
            self.edit_to(step, cx);
            return;
        }
        ui.add_space(8.0);
        warning_notice(
            ui,
            a,
            tr!(
                "After signing, the registration cannot be cancelled — check the collateral and server address."
            ),
        );
        ui.add_space(6.0);
        ui.add(para(
            tr!("The password is needed only to sign the registration. If the wallet is locked, unlock it first."),
            12.0,
            Weight::Regular,
            p.muted,
        ));
        if let Some(error) = self.submit_error.clone() {
            ui.add(danger_para(&p, &crate::text::error_text(&error), 12.0));
        }
        if self.submit_ask.is_some() {
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(14.0).color(p.muted));
                ui.add(para(
                    tr!("Signing and sending…"),
                    13.0,
                    Weight::Regular,
                    p.muted,
                ));
            });
        }
    }

    fn draft_operator(&self) -> String {
        match &self.draft {
            Some(draft) => draft.operator.clone(),
            None => String::new(),
        }
    }

    fn pending_id_row(&self, ui: &mut Ui, a: &mut Assets) {
        if let Some(id) = self.pending_id.clone() {
            id_block(ui, a, tr!("ProTxHash"), &id);
        }
    }

    fn waiting_page(&mut self, ui: &mut Ui, a: &mut Assets, kind: MasternodeKind) {
        let p = a.p;
        let line = |ui: &mut Ui, text: &str| {
            ui.add(para(text, 14.0, Weight::Regular, p.ink).line_height(20.0));
        };
        ui.horizontal(|ui| {
            ui.add(egui::Spinner::new().size(18.0).color(p.muted));
            ui.add(para(
                tr!("Waiting for network confirmation"),
                15.0,
                Weight::SemiBold,
                p.ink,
            ));
        });
        line(
            ui,
            if kind == MasternodeKind::Regular {
                tr!(
                    "The registration transaction has been sent. This is not yet confirmation: the masternode will appear in the list only after the network confirms it."
                )
            } else {
                tr!(
                    "The registration transaction has been sent. This is not yet confirmation: the EvoNode will appear in the list only after the network confirms it."
                )
            },
        );
        self.pending_id_row(ui, a);
        info_notice(
            ui,
            a,
            tr!(
                "You can minimize the window to the list — the status is kept, including after restarting the wallet. The registration is not complete until confirmation."
            ),
        );
        if self.checking {
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(14.0).color(p.muted));
                ui.add(para(
                    tr!("Requesting the registration status"),
                    13.0,
                    Weight::Regular,
                    p.muted,
                ));
            });
        }
        if let Some(error) = self.status_error.clone() {
            ui.add(danger_para(&p, &crate::text::error_text(&error), 12.0));
        }
    }

    fn unknown_page(&mut self, ui: &mut Ui, a: &mut Assets, kind: MasternodeKind) {
        let p = a.p;
        let line = |ui: &mut Ui, text: &str| {
            ui.add(para(text, 14.0, Weight::Regular, p.ink).line_height(20.0));
        };
        warning_notice(
            ui,
            a,
            tr!(
                "The registration transaction may have been sent. Do not send it again until we check the status."
            ),
        );
        ui.add_space(4.0);
        line(
            ui,
            tr!(
                "Resending will become available only if the network confirms the transaction is missing."
            ),
        );
        line(
            ui,
            if kind == MasternodeKind::Regular {
                tr!(
                    "A masternode will appear in the list after the network confirms it. Open the row to check the status."
                )
            } else {
                tr!(
                    "An EvoNode will appear in the list after the network confirms it. Open the row to check the status."
                )
            },
        );
        self.pending_id_row(ui, a);
        line(ui, tr!("Checking remains in the list"));
        if self.checking {
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(14.0).color(p.muted));
                ui.add(para(
                    tr!("Requesting the registration status"),
                    13.0,
                    Weight::Regular,
                    p.muted,
                ));
            });
        }
        if let Some(error) = self.status_error.clone() {
            ui.add(danger_para(&p, &crate::text::error_text(&error), 12.0));
        }
    }

    fn not_found_page(&mut self, ui: &mut Ui, a: &mut Assets) {
        let p = a.p;
        ui.add(para(
            tr!("Exchanging with the network."),
            14.0,
            Weight::Regular,
            p.ink,
        ));
        ui.add_space(4.0);
        ui.add(para(
            tr!("Transaction not found"),
            15.0,
            Weight::SemiBold,
            p.ink,
        ));
        ui.add(para(
            tr!(
                "“Send again” returns to the review step with the saved details — the password will be needed again."
            ),
            13.0,
            Weight::Regular,
            p.ink,
        ));
        info_notice(ui, a, tr!("The step details are saved"));
        self.pending_id_row(ui, a);
        if let Some(error) = self.status_error.clone() {
            ui.add(danger_para(&p, &crate::text::error_text(&error), 12.0));
        }
    }

    fn rejected_page(&mut self, ui: &mut Ui, a: &mut Assets) {
        let p = a.p;
        ui.add(para(
            tr!("The collateral is not confirmed or is already in use."),
            14.0,
            Weight::Regular,
            p.ink,
        ));
        ui.add_space(4.0);
        ui.add(para(
            tr!("Choose another collateral or method."),
            14.0,
            Weight::Regular,
            p.ink,
        ));
        ui.add_space(4.0);
        ui.add(para(
            tr!("The rest of the data is kept"),
            13.0,
            Weight::Regular,
            p.muted,
        ));
        if let Some(reason) = self.rejection_reason.clone() {
            ui.add(muted_para(&p, &reason, 11.0));
        }
    }

    fn success_page(&mut self, ui: &mut Ui, a: &mut Assets, kind: MasternodeKind) {
        confirmed_notice(
            ui,
            a,
            if kind == MasternodeKind::Regular {
                tr!("A masternode is confirmed by the network. Registration is complete.")
            } else {
                tr!("An EvoNode is confirmed by the network. Registration is complete.")
            },
        );
        self.pending_id_row(ui, a);
    }

    #[allow(clippy::too_many_lines, reason = "one footer layout")]
    #[allow(clippy::cognitive_complexity, reason = "one footer layout")]
    fn footer(
        &mut self,
        ui: &mut Ui,
        a: &mut Assets,
        cx: &mut Ctx,
        step: Step,
        kind: MasternodeKind,
    ) -> bool {
        let mut close = false;
        let mut transfer_gate = None;
        let mut service_gate = None;
        let mut review_gate = None;
        match step {
            Step::Transfer => {
                let now = cx.now;
                let refused = self.transfer_password.refused;
                let gate = secret_password::Gate::of(
                    cx.snap.wallets.iter().find(|w| w.open),
                    refused,
                    &mut self.cut,
                    now.timestamp(),
                );
                if self.draft.is_some() {
                    password_block(
                        ui,
                        a,
                        "registration-transfer-password",
                        &mut self.transfer_password,
                        &gate,
                        tr!("Wrong password"),
                        now,
                    );
                }
                transfer_gate = Some(gate);
            }
            Step::Service
                if matches!(
                    self.bls.phase(),
                    r6::Phase::AskPassword | r6::Phase::Waiting
                ) =>
            {
                let now = cx.now;
                let refused = secret_password::refused(self.bls.refused());
                let gate = secret_password::Gate::of(
                    cx.snap.wallets.iter().find(|w| w.open),
                    refused,
                    &mut self.cut,
                    now.timestamp(),
                );
                field_label(ui, &a.p, tr!("Wallet password"));
                if text_field_secret(
                    ui,
                    &a.p,
                    "registration-secret-password",
                    self.bls.password(),
                    "",
                    FieldKind::Password,
                    |_| {},
                )
                .changed()
                {
                    self.bls.password_changed();
                }
                let error = match self.bls.refused() {
                    Some(CoreError::WrongPassword) => {
                        Some(tr!("Wrong password. Try again.").to_string())
                    }
                    Some(CoreError::TooManyTries { .. }) | None => None,
                    Some(error) => Some(crate::text::error_text(error)),
                };
                secret_password::lines(ui, a, &gate, error.as_deref(), now);
                service_gate = Some(gate);
            }
            Step::Review => {
                let now = cx.now;
                let refused = self.review_password.refused;
                let gate = secret_password::Gate::of(
                    cx.snap.wallets.iter().find(|w| w.open),
                    refused,
                    &mut self.cut,
                    now.timestamp(),
                );
                ui.add_enabled_ui(
                    self.preview_ask.is_none() && self.submit_ask.is_none(),
                    |ui| {
                        password_block(
                            ui,
                            a,
                            "registration-review-password",
                            &mut self.review_password,
                            &gate,
                            tr!("Wrong password. The summary is kept — enter the password again."),
                            now,
                        );
                    },
                );
                review_gate = Some(gate);
            }
            _ => {}
        }
        button_row(ui, |ui| match step {
            Step::Type => {
                if button(ui, a, tr!("Cancel"), ButtonKind::Secondary, None).clicked() {
                    close = true;
                }
                if button(ui, a, tr!("Continue"), ButtonKind::Primary, None).clicked()
                    && let Some(kind) = self.kind
                {
                    self.cancel_preview(cx);
                    self.step = Some(Step::Collateral);
                    self.method = None;
                    let command = self.start_draft(kind);
                    cx.send(command);
                }
            }
            Step::Collateral => {
                if button(ui, a, tr!("Back"), ButtonKind::Secondary, None).clicked() {
                    self.step = Some(Step::Type);
                }
            }
            Step::Existing => {
                if button(
                    ui,
                    a,
                    tr!("Back to collateral methods"),
                    ButtonKind::Secondary,
                    None,
                )
                .clicked()
                {
                    self.step = Some(Step::Collateral);
                    self.after_recheck = None;
                }
                let ready = self.selected.is_some()
                    && self.request.is_none()
                    && self.after_recheck.is_none()
                    && self.draft.is_some();
                if button_enabled(ui, a, tr!("Continue"), ButtonKind::Primary, None, ready)
                    .clicked()
                    && let Some(kind) = self.kind
                {
                    self.after_recheck = Some(Step::Keys);
                    let command = self.query(kind, true);
                    cx.send(command);
                }
            }
            Step::Transfer => {
                if button(
                    ui,
                    a,
                    tr!("Back to collateral methods"),
                    ButtonKind::Secondary,
                    None,
                )
                .clicked()
                {
                    self.step = Some(Step::Collateral);
                    self.transfer_error = None;
                    self.transfer_password.forget();
                }
                let Some(gate) = transfer_gate else {
                    return;
                };
                let ready = self.draft.is_some()
                    && !self.transfer_password.password.is_empty()
                    && !gate.paused()
                    && self.transfer_ask.is_none();
                if secret_password::send_button(
                    ui,
                    a,
                    tr!("Sign and send"),
                    ButtonKind::Primary,
                    None,
                    ready,
                    &gate,
                )
                .clicked()
                {
                    let ask = self.ask();
                    let password = self.transfer_password.password.to_password();
                    self.transfer_ask = Some(ask);
                    self.transfer_error = None;
                    cx.send(Command::TransferRegistrationCollateral { ask, password });
                }
            }
            Step::TransferPending => {
                if button(ui, a, tr!("Minimize to list"), ButtonKind::Secondary, None).clicked() {
                    close = true;
                }
                let ready = self.transfer_check_ask.is_none() && self.transfer_txid.is_some();
                let label = if self.transfer_checking {
                    tr!("Checking status…")
                } else {
                    tr!("Check status")
                };
                if button_enabled(ui, a, label, ButtonKind::Primary, None, ready).clicked() {
                    self.send_transfer_check(cx);
                }
            }
            Step::TransferConfirmed => {
                if button(ui, a, tr!("Minimize to list"), ButtonKind::Secondary, None).clicked() {
                    close = true;
                }
                if button(
                    ui,
                    a,
                    tr!("Return to the wizard"),
                    ButtonKind::Primary,
                    None,
                )
                .clicked()
                {
                    self.method = Some(RegistrationCollateralMethod::Transfer);
                    self.step = Some(Step::Keys);
                }
            }
            Step::Internal => {
                if button(
                    ui,
                    a,
                    tr!("Back to collateral methods"),
                    ButtonKind::Secondary,
                    None,
                )
                .clicked()
                {
                    self.step = Some(Step::Collateral);
                }
                let ready = self.draft.is_some();
                if button_enabled(ui, a, tr!("Continue"), ButtonKind::Primary, None, ready)
                    .clicked()
                {
                    self.method = Some(RegistrationCollateralMethod::Internal);
                    self.step = Some(Step::Keys);
                }
            }
            Step::Keys => {
                if button(ui, a, tr!("Back"), ButtonKind::Secondary, None).clicked() {
                    self.method = None;
                    self.step = Some(Step::Collateral);
                }
                let ready = self.draft.is_some();
                if button_enabled(ui, a, tr!("Continue"), ButtonKind::Primary, None, ready)
                    .clicked()
                {
                    self.step = Some(Step::Service);
                    self.address_error = None;
                    self.operator_error = None;
                    self.preview_error = None;
                }
            }
            Step::Service => match self.bls.phase() {
                r6::Phase::AskPassword | r6::Phase::Waiting => {
                    if button(ui, a, tr!("Back"), ButtonKind::Secondary, None).clicked()
                        && self.bls.phase() == r6::Phase::AskPassword
                    {
                        self.bls.back();
                    }
                    let Some(gate) = service_gate else {
                        return;
                    };
                    let ready = self.bls.can_submit() && !gate.paused();
                    if self.bls.waiting() {
                        ui.add(egui::Spinner::new().size(14.0).color(a.p.muted));
                    } else if secret_password::send_button(
                        ui,
                        a,
                        tr!("Show secret"),
                        ButtonKind::Primary,
                        None,
                        ready,
                        &gate,
                    )
                    .clicked()
                        && self.bls.can_submit()
                    {
                        let ask = self.ask();
                        let password = self.bls.password().to_password();
                        if self.bls.submit() {
                            self.secret_ask = Some(ask);
                            cx.send(Command::RevealRegistrationSecret { ask, password });
                        }
                    }
                }
                r6::Phase::Hidden | r6::Phase::Shown => {
                    if button(ui, a, tr!("Back"), ButtonKind::Secondary, None).clicked() {
                        self.back_to_keys(ui.ctx());
                        return;
                    }
                    let ready = self.draft.is_some() && self.preview_ask.is_none();
                    if button_enabled(ui, a, tr!("Continue"), ButtonKind::Primary, None, ready)
                        .clicked()
                    {
                        let mut valid = true;
                        if let Some(error) = service_address_error(&self.service) {
                            self.address_error = Some(error);
                            valid = false;
                        }
                        if self.separate {
                            let key = self.operator_key.trim().to_owned();
                            if key.is_empty() {
                                self.operator_error =
                                    Some(tr!("Enter the operator public key (BLS)"));
                                valid = false;
                            } else if hex_of_len(&key, 64) {
                                self.operator_key.clear();
                                self.operator_error = Some(tr!(
                                    "This is a private key. Do not paste it into the wallet — it must stay on the server. Enter the operator public key (BLS)."
                                ));
                                valid = false;
                            } else if !hex_of_len(&key, 96) {
                                self.operator_error =
                                    Some(tr!("Check the format of the BLS public key."));
                                valid = false;
                            }
                        }
                        if valid && let Some(terms) = self.build_terms() {
                            self.cancel_preview(cx);
                            self.hide_secret(ui.ctx());
                            cx.send(self.request_preview(terms));
                        }
                    }
                }
            },
            Step::Review => {
                if button(ui, a, tr!("Cancel"), ButtonKind::Secondary, None).clicked() {
                    close = true;
                }
                let Some(gate) = review_gate else {
                    return;
                };
                let can_submit = self.preview.is_some() || self.resending;
                let ready = can_submit
                    && !self.review_password.password.is_empty()
                    && !gate.paused()
                    && self.submit_ask.is_none();
                let label = if self.resending {
                    tr!("Send again")
                } else {
                    tr!("Register")
                };
                if secret_password::send_button(
                    ui,
                    a,
                    label,
                    ButtonKind::Primary,
                    None,
                    ready,
                    &gate,
                )
                .clicked()
                {
                    let ask = self.ask();
                    let password = self.review_password.password.to_password();
                    self.review_password.password.forget();
                    self.submit_ask = Some(ask);
                    self.submit_error = None;
                    if self.resending {
                        if let Some(id) = self.pending_id.clone() {
                            cx.send(Command::ResendRegistration { ask, id, password });
                        }
                    } else if let Some(preview) = self.preview.as_ref() {
                        cx.send(Command::SubmitRegistration {
                            ask,
                            ticket: preview.ticket,
                            password,
                        });
                    }
                }
            }
            Step::Waiting | Step::Unknown => {
                if button(ui, a, tr!("Minimize to list"), ButtonKind::Secondary, None).clicked() {
                    close = true;
                }
                let ready = self.status_ask.is_none() && self.pending_id.is_some();
                let label = if self.checking {
                    tr!("Checking status…")
                } else {
                    tr!("Check status")
                };
                if button_enabled(ui, a, label, ButtonKind::Primary, None, ready).clicked() {
                    self.send_status_check(cx);
                }
            }
            Step::NotFound => {
                if button(ui, a, tr!("Close"), ButtonKind::Secondary, None).clicked() {
                    close = true;
                }
                if button(ui, a, tr!("Send again"), ButtonKind::Primary, None).clicked() {
                    self.resending = true;
                    self.review_password.forget();
                    self.submit_error = None;
                    self.status_error = None;
                    self.step = Some(Step::Review);
                }
            }
            Step::Rejected => {
                if button(ui, a, tr!("Close"), ButtonKind::Secondary, None).clicked() {
                    close = true;
                }
                if button(
                    ui,
                    a,
                    tr!("Change collateral method"),
                    ButtonKind::Primary,
                    None,
                )
                .clicked()
                {
                    self.cancel_preview(cx);
                    self.rejection_reason = None;
                    self.method = None;
                    self.request = None;
                    self.coins = None;
                    self.selected = None;
                    self.selection_lost = false;
                    self.failure = None;
                    self.step = Some(Step::Collateral);
                }
            }
            Step::Success => {
                if button(ui, a, tr!("Close"), ButtonKind::Primary, None).clicked() {
                    close = true;
                }
            }
        });
        let _ = kind;
        close
    }
}

fn password_block(
    ui: &mut Ui,
    a: &mut Assets,
    id: &str,
    form: &mut PasswordInput,
    gate: &secret_password::Gate,
    error_hint: &str,
    now: chrono::DateTime<chrono::Local>,
) -> bool {
    let p = a.p;
    let mut changed = false;
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 6.0;
        field_label(ui, &p, tr!("Wallet password"));
        let response = text_field_secret(
            ui,
            &p,
            id,
            &mut form.password,
            "",
            FieldKind::Password,
            |_| {},
        );
        if response.changed() {
            form.wrong = false;
            changed = true;
        }
    });
    let error = form.wrong.then_some(error_hint);
    let gate = *gate;
    secret_password::lines(ui, a, &gate, error, now);
    changed
}

fn collateral_caption() -> String {
    format!("{} · txid:vout", tr!("Collateral"))
}

/// A caption with the copy icon on the right and the id whole below it.
fn id_block(ui: &mut Ui, a: &mut Assets, caption: &str, id: &str) {
    let p = a.p;
    ui.horizontal(|ui| {
        ui.add(para(caption, 12.0, Weight::Regular, p.muted));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let (at, _) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::hover());
            copy_icon_at(ui, a, id, caption, at);
        });
    });
    full_id(ui, a, id, false);
}

/// A full-width option for one `txid:vout`: fixed to the dialog width, the full id in mono 13
/// wrapped at any character, its amount and confirmation in the caption, selected by an ink
/// border and a visible radio marker.
fn outpoint_card(
    ui: &mut Ui,
    a: &mut Assets,
    id: &str,
    selected: bool,
    kind: MasternodeKind,
) -> egui::Response {
    let p = a.p;
    let width = ui.available_width();
    let back = ui.painter().add(egui::Shape::Noop);
    let color = if selected { p.text } else { p.muted };
    let caption = format!(
        "{} · {} · {}",
        collateral_caption(),
        kind_amount(kind),
        tr!("Confirmed")
    );
    let mut copy_at = None;
    let inner = egui::Frame::new()
        .inner_margin(Margin {
            left: 14,
            right: 16,
            top: 9,
            bottom: 9,
        })
        .show(ui, |ui| {
            ui.set_width((width - 30.0).max(1.0));
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                let (spot, _) = ui.allocate_exact_size(vec2(20.0, 20.0), Sense::hover());
                ui.painter().circle_stroke(
                    spot.center(),
                    8.0,
                    Stroke::new(1.0, if selected { p.ink } else { p.muted }),
                );
                if selected {
                    ui.painter().circle_filled(spot.center(), 4.0, p.ink);
                }
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 4.0;
                    ui.set_width((width - 58.0).max(1.0));
                    ui.horizontal(|ui| {
                        ui.add(para(&caption, 12.0, Weight::Regular, p.muted));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let (at, _) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::hover());
                            copy_at = Some(at);
                        });
                    });
                    let mut job = egui::text::LayoutJob::single_section(
                        id.to_owned(),
                        egui::TextFormat {
                            font_id: mono(13.0, Weight::Medium),
                            color,
                            line_height: Some(18.0),
                            ..Default::default()
                        },
                    );
                    job.wrap = egui::text::TextWrapping {
                        max_width: (width - 58.0).max(1.0),
                        max_rows: usize::MAX,
                        break_anywhere: true,
                        overflow_character: None,
                    };
                    ui.add(egui::Label::new(job).selectable(false));
                });
            });
        });
    let rect = inner.response.rect;
    let resp = ui.interact(
        rect,
        ui.id().with(("registration-outpoint", id)),
        Sense::click(),
    );
    named_choice(&resp, egui::WidgetType::RadioButton, selected, id);
    let (fill, stroke) = if selected {
        (p.raised, p.ink)
    } else if resp.hovered() {
        (p.raised, p.line)
    } else {
        (p.bg, p.line)
    };
    ui.painter().set(
        back,
        egui::epaint::RectShape::new(
            rect,
            CornerRadius::same(12),
            fill,
            Stroke::new(1.0, stroke),
            StrokeKind::Inside,
        ),
    );
    if let Some(at) = copy_at {
        copy_icon_at(ui, a, id, &collateral_caption(), at);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A full-width method row; both its text and its trailing control activate the same action.
fn choice_row(
    ui: &mut Ui,
    a: &mut Assets,
    icon: &str,
    title: &str,
    detail: &str,
    selected: Option<bool>,
) -> egui::Response {
    let p = a.p;
    let width = ui.available_width();
    let row = ui.horizontal(|ui| {
        ui.set_min_width(width);
        ui.set_min_height(if detail.is_empty() { 48.0 } else { 64.0 });
        if let Some(on) = selected {
            let (r, _) = ui.allocate_exact_size(egui::vec2(24.0, 24.0), egui::Sense::hover());
            ui.painter().circle_stroke(
                r.center(),
                8.0,
                egui::Stroke::new(1.0, if on { p.ink } else { p.muted }),
            );
            if on {
                ui.painter().circle_filled(r.center(), 4.0, p.ink);
            }
        } else {
            ui.add(a.icons.icon(icon, p.muted, &p, 24.0));
        }
        let text_width =
            (ui.available_width() - if selected.is_some() { 0.0 } else { 32.0 }).max(1.0);
        ui.vertical(|ui| {
            ui.set_width(text_width);
            ui.add(para(title, 14.0, Weight::Medium, p.ink));
            if !detail.is_empty() {
                ui.add(para(detail, 13.0, Weight::Regular, p.muted));
            }
        });
        if selected.is_none() {
            ui.add(a.icons.icon("chevron-right", p.muted, &p, 18.0));
        }
    });
    let r = ui.interact(
        row.response.rect,
        ui.id().with(("registration-row", title)),
        egui::Sense::click(),
    );
    if let Some(on) = selected {
        named_choice(&r, egui::WidgetType::RadioButton, on, title);
    } else {
        r.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, true, crate::i18n::spoken(title))
        });
    }
    ui.separator();
    r
}

impl ScreenState for Registration {
    fn forget(&mut self, _: Why) {
        let wipe = self.leave();
        self.wipe_requested = wipe;
    }
    #[cfg(all(test, demo_core, feature = "dev-tools"))]
    fn flows(&mut self) -> Vec<&mut dyn crate::components::spend_flow::AnyFlow> {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draft() -> RegistrationDraft {
        RegistrationDraft {
            kind: MasternodeKind::Regular,
            owner: "11".repeat(20),
            voting: "22".repeat(20),
            operator: "33".repeat(48),
            platform_node_id: None,
            payout_address: "yPayout".into(),
            collateral_address: "yCollateral".into(),
        }
    }

    #[test]
    fn registration_binds_confirmation_to_the_requested_output_and_distinguishes_lookup_failure() {
        let mut state = Registration::default();
        state.open();
        state.step = Some(Step::Existing);
        let kind = state.kind.unwrap();
        state.query(kind, false);
        let first = String::from("a:0");
        let second = String::from("b:1");
        state.on_collateral(state.serial, &Ok(vec![first.clone(), second.clone()]));
        assert_eq!(state.selected.as_ref(), Some(&first));
        state.after_recheck = Some(Step::Keys);
        state.query(kind, true);
        // Even a programmatic selection change must not confirm a different output.
        state.selected = Some(second.clone());
        state.on_collateral(state.serial, &Ok(vec![second.clone()]));
        assert_eq!(state.step, Some(Step::Existing));
        assert!(state.selection_lost);
        state.selected = Some(second.clone());
        state.query(kind, true);
        state.on_collateral(state.serial, &Err(CoreError::NotSynced));
        assert_eq!(state.failure, Some(LookupFailure::Sync));
        assert!(!state.selection_lost);
        state.query(kind, false);
        state.on_collateral(
            state.serial,
            &Err(CoreError::NotAvailable("local proof".into())),
        );
        assert_eq!(state.failure, Some(LookupFailure::Unverified));
        assert!(!state.selection_lost);
        assert!(state.selected.is_none());
        assert!(state.coins.is_none());
        state.query(kind, false);
        state.on_collateral(state.serial, &Ok(Vec::new()));
        assert_eq!(state.failure, None);
        assert_eq!(state.coins, Some(Vec::new()));
    }

    #[test]
    fn registration_shows_no_sync_wait_once_done_and_retries_a_not_synced_lookup() {
        let mut state = Registration::default();
        state.open();
        state.step = Some(Step::Existing);
        let kind = state.kind.unwrap();
        state.query(kind, false);
        assert!(state.retry_answer().is_none());
        state.on_collateral(state.serial, &Err(CoreError::NotSynced));
        assert_eq!(state.retry_answer(), Some(true));
        assert!(state.waits_for_sync(false), "the sync is not done: wait");
        assert!(
            !state.waits_for_sync(true),
            "the sync is done: keep checking, not a sync wait"
        );
        state.query(kind, false);
        assert!(state.retry_answer().is_none(), "asked, not answered yet");
        state.on_collateral(
            state.serial,
            &Err(CoreError::NotAvailable("local proof".into())),
        );
        assert_eq!(state.retry_answer(), Some(false));
        assert!(!state.waits_for_sync(false));
    }

    #[test]
    fn registration_rechecks_exact_selection_and_drops_stale_wallet_responses() {
        let mut state = Registration::default();
        state.open();
        let kind = state.kind.unwrap();
        state.step = Some(Step::Existing);
        state.query(kind, false);
        let id = String::from("first:1");
        state.on_collateral(state.serial, &Ok(vec![id.clone()]));
        assert_eq!(state.selected.as_ref(), Some(&id));
        state.after_recheck = Some(Step::Keys);
        state.query(kind, true);
        let stale = state.serial;
        state.on_collateral(stale, &Ok(Vec::new()));
        assert_eq!(state.step, Some(Step::Existing));
        assert_eq!(state.selected, None);
        state.query(kind, false);
        state.on_collateral(state.serial, &Ok(vec![id.clone()]));
        state.after_recheck = Some(Step::Keys);
        state.query(kind, true);
        state.on_collateral(state.serial, &Ok(vec![id.clone()]));
        assert_eq!(state.step, Some(Step::Keys));
        assert_eq!(state.method, Some(RegistrationCollateralMethod::Existing));
        state.forget(Why::WalletSwitch);
        state.open();
        state.kind = Some(MasternodeKind::Evonode);
        state.step = Some(Step::Existing);
        state.query(MasternodeKind::Evonode, false);
        state.on_collateral(stale, &Ok(vec![id]));
        assert!(state.coins.is_none());
        assert_eq!(state.kind, Some(MasternodeKind::Evonode));
    }

    #[test]
    fn resolving_collateral_retries_and_then_reports_insufficient_data() {
        let mut state = Registration::default();
        state.open();
        let kind = state.kind.unwrap();
        state.step = Some(Step::Existing);
        state.query(kind, false);
        state.on_collateral(state.serial, &Err(CoreError::CollateralResolving));
        assert_eq!(state.failure, Some(LookupFailure::Resolving));
        let retry_at = state.retry_at.expect("retry delay");
        assert!(
            state
                .resolving_retry(retry_at - Duration::from_millis(1))
                .is_none()
        );
        assert_eq!(state.failure, Some(LookupFailure::Resolving));
        assert!(matches!(
            state.resolving_retry(retry_at),
            Some(Command::ListRegistrationCollateral { kind: requested, .. }) if requested == kind
        ));
        assert_eq!(state.resolving_retries, 1);
        assert!(state.request.is_some());
        for retry in 2..=5 {
            state.on_collateral(state.serial, &Err(CoreError::CollateralResolving));
            assert_eq!(state.failure, Some(LookupFailure::Resolving));
            let due = state.retry_at.expect("retry delay");
            assert!(matches!(
                state.resolving_retry(due),
                Some(Command::ListRegistrationCollateral { kind: requested, .. }) if requested == kind
            ));
            assert_eq!(state.resolving_retries, retry);
        }
        state.on_collateral(state.serial, &Err(CoreError::CollateralResolving));
        assert_eq!(state.failure, Some(LookupFailure::Unverified));
        assert!(state.retry_at.is_none());
    }

    #[test]
    fn operator_reward_shows_as_percent_without_losing_hundredths() {
        assert_eq!(operator_reward_text(0), "0%");
        assert_eq!(operator_reward_text(1), "0.01%");
        assert_eq!(operator_reward_text(10), "0.1%");
        assert_eq!(operator_reward_text(250), "2.5%");
        assert_eq!(operator_reward_text(10_000), "100%");
    }

    #[test]
    fn terms_include_collateral_operator_and_default_reward() {
        let mut state = Registration::default();
        state.open();
        state.kind = Some(MasternodeKind::Evonode);
        state.method = Some(RegistrationCollateralMethod::Transfer);
        state.transfer_txid = Some("ab".repeat(32));
        state.service = " 203.0.113.7:19999 ".into();
        state.separate = true;
        state.operator_key = "CD".repeat(48);
        let terms = state.build_terms().unwrap();
        assert_eq!(terms.kind, MasternodeKind::Evonode);
        assert_eq!(terms.collateral.as_deref(), Some("ab".repeat(32).as_str()));
        assert_eq!(terms.service, "203.0.113.7:19999");
        assert_eq!(terms.operator.as_deref(), Some("cd".repeat(48).as_str()));
        assert_eq!(terms.operator_reward, 0);
        assert_eq!(terms.payout_address, None);
    }

    fn preview(ticket: [u8; 16]) -> RegistrationPreview {
        RegistrationPreview {
            ticket,
            kind: MasternodeKind::Regular,
            method: RegistrationCollateralMethod::Internal,
            collateral_outpoint: None,
            owner: [1; 20],
            voting: [2; 20],
            operator: "33".repeat(48),
            service: "203.0.113.7:19999".into(),
            payout_address: "yPayout".into(),
            operator_reward: 0,
            fee_duffs: 1,
            platform_node_id: None,
            platform_ports: None,
        }
    }

    #[test]
    fn submission_outcomes_move_the_wizard_and_keep_the_identifier() {
        let mut state = Registration::default();
        state.open();
        state.kind = Some(MasternodeKind::Regular);
        state.step = Some(Step::Review);
        state.draft = Some(draft());
        state.preview = Some(preview([7; 16]));
        let ask = state.ask();
        state.submit_ask = Some(ask);
        state.on_submitted(
            ask,
            &Ok(RegistrationSubmitResult::Sent {
                id: "aa".repeat(32),
            }),
        );
        assert_eq!(state.step, Some(Step::Waiting));
        assert_eq!(state.pending_id.as_deref(), Some("aa".repeat(32).as_str()));
        assert!(state.preview.is_none());

        let ask = state.ask();
        state.status_ask = Some(ask);
        state.on_status(ask, &"aa".repeat(32), &Ok(RegistrationStatus::NotFound));
        assert_eq!(state.step, Some(Step::NotFound));
        assert!(!state.resending);

        let ask = state.ask();
        state.status_ask = Some(ask);
        state.on_status(ask, &"aa".repeat(32), &Ok(RegistrationStatus::Confirmed));
        assert_eq!(state.step, Some(Step::Success));

        state.step = Some(Step::Review);
        state.resending = true;
        let ask = state.ask();
        state.submit_ask = Some(ask);
        state.on_submitted(
            ask,
            &Ok(RegistrationSubmitResult::Rejected {
                reason: "bad-protx-collateral".into(),
            }),
        );
        assert_eq!(state.step, Some(Step::Rejected));
        assert_eq!(
            state.rejection_reason.as_deref(),
            Some("bad-protx-collateral")
        );
        assert!(state.pending_id.is_none());
    }

    fn service_with_preview_request() -> (Registration, u64) {
        let mut state = Registration {
            step: Some(Step::Service),
            draft: Some(draft()),
            kind: Some(MasternodeKind::Regular),
            method: Some(RegistrationCollateralMethod::Internal),
            service: preview([1; 16]).service,
            ..Registration::default()
        };
        let terms = state.build_terms().unwrap();
        let Command::PreviewRegistration { ask, .. } = state.request_preview(terms) else {
            panic!("expected a preview request")
        };
        (state, ask)
    }

    #[test]
    fn back_to_keys_discards_both_late_preview_outcomes() {
        for result in [Ok(preview([1; 16])), Err(CoreError::NotSynced)] {
            let (mut state, ask) = service_with_preview_request();
            state.review_password.refused = Some(99);
            state.back_to_keys(&egui::Context::default());
            assert!(state.preview_ask.is_none());
            assert!(state.preview_terms.is_none());
            state.on_preview(ask, &result);
            assert_eq!(state.step, Some(Step::Keys));
            assert!(state.preview.is_none());
            assert!(state.preview_error.is_none());
            assert_eq!(state.review_password.refused, Some(99));
            assert!(state.outbox.is_empty());
        }
    }

    #[test]
    fn a_replaced_service_request_cannot_disturb_the_new_preview_or_ticket() {
        let (mut state, first) = service_with_preview_request();
        state.service = "203.0.113.8:19999".into();
        state.service_address_changed();
        assert!(state.preview_ask.is_none());
        assert!(state.preview_terms.is_none());
        let terms = state.build_terms().unwrap();
        let Command::PreviewRegistration { ask, .. } = state.request_preview(terms.clone()) else {
            panic!("expected a replacement preview")
        };
        assert_ne!(first, ask);
        state.on_preview(first, &Ok(preview([1; 16])));
        assert_eq!(state.step, Some(Step::Service));
        assert_eq!(state.preview_ask, Some(ask));
        assert!(state.preview.is_none());
        let mut replacement = preview([2; 16]);
        replacement.service.clone_from(&terms.service);
        state.on_preview(ask, &Ok(replacement.clone()));
        state.on_preview(first, &Err(CoreError::NotSynced));
        state.on_preview(first, &Ok(preview([1; 16])));
        assert_eq!(state.step, Some(Step::Review));
        assert_eq!(state.preview_terms, Some(terms));
        assert_eq!(state.preview, Some(replacement));
        assert!(state.preview_error.is_none());
        assert!(state.outbox.is_empty());
    }

    #[test]
    fn a_wrong_password_refreshes_the_ticket_without_losing_the_draft_or_pause() {
        let mut state = Registration {
            step: Some(Step::Review),
            draft: Some(draft()),
            kind: Some(MasternodeKind::Regular),
            method: Some(RegistrationCollateralMethod::Internal),
            service: preview([1; 16]).service,
            preview: Some(preview([1; 16])),
            ..Registration::default()
        };
        let terms = state.build_terms().unwrap();
        state.preview_terms = Some(terms.clone());
        state.review_password.password = crate::secret::Secret::new("wrong".into());
        let ask = state.ask();
        state.submit_ask = Some(ask);
        state.on_submitted(ask, &Err(CoreError::WrongPassword));
        assert_eq!(state.step, Some(Step::Review));
        assert!(state.review_password.wrong);
        assert!(state.review_password.password.is_empty());
        assert!(state.preview.is_none());
        assert_eq!(state.draft, Some(draft()));
        let refresh = state.preview_ask.unwrap();
        assert_ne!(refresh, ask);
        assert!(matches!(state.outbox.as_slice(),
            [Command::PreviewRegistration { ask, terms: retry }] if *ask == refresh && retry == &terms
        ));
        state.on_preview(ask, &Ok(preview([1; 16])));
        assert!(state.preview.is_none());
        state.on_preview(refresh, &Ok(preview([2; 16])));
        assert!(state.review_password.wrong);
        assert_eq!(state.preview, Some(preview([2; 16])));
        state.on_preview(ask, &Err(CoreError::NotSynced));
        assert_eq!(state.preview, Some(preview([2; 16])));
        state.outbox.clear();
        let ask = state.ask();
        state.submit_ask = Some(ask);
        state.review_password.password = crate::secret::Secret::new("right".into());
        state.on_submitted(ask, &Err(CoreError::TooManyTries { until: 99 }));
        assert!(!state.review_password.wrong);
        assert_eq!(state.review_password.refused, Some(99));
        assert!(state.review_password.password.is_empty());
        assert!(state.preview.is_none());
        let next_refresh = state.preview_ask.unwrap();
        state.on_preview(refresh, &Err(CoreError::NotSynced));
        assert_eq!(state.preview_ask, Some(next_refresh));
        assert_eq!(state.step, Some(Step::Review));
        assert_eq!(state.review_password.refused, Some(99));
        state.on_preview(next_refresh, &Ok(preview([3; 16])));
        assert_eq!(state.review_password.refused, Some(99));
        assert_eq!(state.preview, Some(preview([3; 16])));
    }

    #[test]
    fn refresh_failure_allows_editing_and_resend_never_requests_a_new_plan() {
        let mut state = Registration {
            step: Some(Step::Review),
            preview_ask: Some(1),
            service: preview([1; 16]).service,
            ..Registration::default()
        };
        state.on_preview(1, &Err(CoreError::NotSynced));
        assert_eq!(state.step, Some(Step::Service));
        assert_eq!(state.preview_error, Some(CoreError::NotSynced));
        assert_eq!(state.service, "203.0.113.7:19999");
        state.step = Some(Step::Review);
        state.resending = true;
        state.submit_ask = Some(2);
        state.pending_id = Some("aa".repeat(32));
        state.on_submitted(2, &Err(CoreError::WrongPassword));
        assert!(state.outbox.is_empty());
        assert!(state.review_password.wrong);
        assert!(state.resending);
        assert_eq!(state.pending_id, Some("aa".repeat(32)));
    }

    #[test]
    fn service_and_operator_input_validation_is_specific() {
        assert!(service_address_error("203.0.113.7:19999").is_none());
        assert_eq!(
            service_address_error("203.0.113.7"),
            Some(tr!("Specify a port: for example, 203.0.113.7:19999."))
        );
        assert_eq!(
            service_address_error("host:19999"),
            Some(tr!(
                "Check the server address: IP:port, for example 203.0.113.7:19999."
            ))
        );
        assert!(hex_of_len(&"ab".repeat(48), 96));
        assert!(!hex_of_len(&"ab".repeat(32), 96));
        assert!(hex_of_len(&"ab".repeat(32), 64));
    }

    #[test]
    fn revealed_secret_is_hidden_by_leave_and_hiding_asks_to_wipe() {
        let secret = evolite_api::registration::OperatorSecret::new(Zeroizing::new(
            "cSecretScreenValue".into(),
        ));
        let shown = format!("{secret:?}");
        assert_eq!(shown, "OperatorSecret(hidden)");
        assert!(!shown.contains("cSecretScreenValue"));
        let mut state = Registration::default();
        state.open();
        state.step = Some(Step::Service);
        state.bls.ask_password();
        *state.bls.password() = crate::secret::Secret::new("pw".into());
        state.bls.submit();
        let ask = state.ask();
        state.secret_ask = Some(ask);
        state.on_secret(ask, &Ok(secret));
        assert!(state.bls.visible());
        assert_eq!(state.bls.secret(), Some("cSecretScreenValue"));
        assert!(
            state.bls.hide(),
            "hiding reports that the clipboard must be wiped"
        );
        assert_eq!(state.bls.secret(), None);
    }
}

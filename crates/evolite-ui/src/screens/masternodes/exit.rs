use crate::components::{
    Assets, ButtonKind, FieldKind, button, card, field_label, kv_row_fit, page_header, para,
    text_field_secret, word_chip,
};
use crate::context::Ctx;
use crate::secret::Secret;
use crate::theme::{Weight, mono};
use egui::{Margin, Ui};
use evolite_api::{Command, CoreError, SharedExitFile, SharedExitReview};
use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicU64, Ordering},
    mpsc::Receiver,
};

// The reviewed exit pays a fixed 1,000 duffs; the core checks the same amount at signing.
const EXIT_FEE: u64 = 1000;

#[derive(Default, PartialEq, Eq)]
enum Step {
    #[default]
    Closed,
    Share,
    Review,
    Password,
    Saved,
}

#[derive(Default)]
pub struct Flow {
    /// Only the dedicated dev-tools demo preset exposes the existing exit pilot.
    pub(crate) demo_exit: bool,
    step: Step,
    node: String,
    service: String,
    share_index: u16,
    ask: u64,
    waiting: bool,
    review: Option<SharedExitReview>,
    password: Secret<String>,
    picking: Option<Receiver<Option<PathBuf>>>,
    destination: Option<PathBuf>,
    error: Option<String>,
}

fn ticket() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

impl Flow {
    pub(super) fn begin(&mut self, node: String, index: u16, service: String) {
        *self = Self {
            demo_exit: self.demo_exit,
            step: Step::Share,
            node,
            service,
            share_index: index,
            ..Default::default()
        };
    }

    #[cfg(all(test, demo_core, feature = "dev-tools"))]
    pub(crate) fn arm_for_test(&mut self, ask: u64, path: PathBuf) {
        *self = Self {
            step: Step::Password,
            ask,
            waiting: true,
            password: Secret::new("example".into()),
            destination: Some(path),
            ..Default::default()
        };
    }
    #[cfg(all(test, demo_core, feature = "dev-tools"))]
    pub(crate) fn cleared_for_test(&self) -> bool {
        self.step == Step::Closed && self.password.is_empty() && self.destination.is_none()
    }
    fn request_review(&mut self, cx: &mut Ctx) {
        self.step = Step::Review;
        self.ask = ticket();
        self.waiting = true;
        self.error = None;
        self.review = None;
        cx.send(Command::ReviewSharedExit {
            ask: self.ask,
            pro_tx: self.node.clone(),
            share_index: self.share_index,
            fee: EXIT_FEE,
        });
    }

    pub(crate) fn reviewed(&mut self, ask: u64, result: &Result<SharedExitReview, CoreError>) {
        if self.step != Step::Review || !self.waiting || self.ask != ask {
            return;
        }
        self.waiting = false;
        match result {
            Ok(review) if review.pro_tx == self.node && review.share_index == self.share_index => {
                self.review = Some(review.clone())
            }
            Ok(_) => self.error = Some(tr!("Exit terms changed. Open the share again.").into()),
            Err(e) => self.error = Some(crate::text::error_text(e)),
        }
    }
    pub(crate) fn prepared(&mut self, ask: u64, result: &Result<SharedExitFile, CoreError>) {
        if self.step != Step::Password || !self.waiting || self.ask != ask {
            return;
        }
        self.waiting = false;
        let Some(path) = self.destination.as_ref() else {
            return;
        };
        match result {
            Ok(tx) => match evolite_core::export_shared_exit(path, tx) {
                Ok(()) => {
                    self.step = Step::Saved;
                    self.error = None;
                }
                Err(_) => self.error = Some(tr!("The file could not be saved.").into()),
            },
            Err(e) => self.error = Some(crate::text::error_text(e)),
        }
    }

    pub(super) fn show(&mut self, ui: &mut Ui, a: &mut Assets, cx: &mut Ctx) -> bool {
        if self.step == Step::Closed {
            return false;
        }
        let share = cx
            .wallet()
            .masternodes
            .iter()
            .find(|node| node.pro_tx == self.node)
            .and_then(|node| node.share.as_ref())
            .filter(|share| share.index == self.share_index);
        let Some(share) = share.filter(|_| cx.network() == evolite_api::Network::Testnet) else {
            *self = Self::default();
            return false;
        };
        let quantity = format!(
            tr!("{} of {}"),
            crate::format::balance(share.mine),
            crate::format::balance(share.total)
        );
        let p = a.p;
        ui.label(crate::i18n::own(&format!(
            "{}  ›  {}  ›  {}",
            crate::i18n::spoken(tr!("Masternodes")),
            crate::i18n::spoken(tr!("Shared masternode")),
            crate::i18n::spoken(tr!("Your share"))
        )));
        page_header(ui, a, tr!("Exit shared masternode"), None, |_, _| {});
        egui::ScrollArea::vertical().show(ui, |ui| {
            card(&p, Margin::same(20)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                self.draw_card(ui, a, cx, &quantity);
            });
        });
        if let Some(rx) = &self.picking {
            use std::sync::mpsc::TryRecvError;
            match rx.try_recv() {
                Ok(Some(path)) => {
                    if let Some(review) = &self.review {
                        self.ask = ticket();
                        self.waiting = true;
                        cx.send(Command::PrepareSharedExit {
                            ask: self.ask,
                            approved: review.clone(),
                            password: self.password.to_password(),
                        });
                        self.password = Default::default();
                        self.destination = Some(path);
                    }
                    self.picking = None;
                }
                Ok(None) | Err(TryRecvError::Disconnected) => {
                    self.password = Default::default();
                    self.picking = None;
                }
                Err(TryRecvError::Empty) => ui
                    .ctx()
                    .request_repaint_after(std::time::Duration::from_millis(100)),
            }
        }
        true
    }
    fn draw_step(&mut self, ui: &mut Ui, a: &mut Assets, quantity: &str) {
        let p = a.p;
        match self.step {
            Step::Share => {
                kv_row_fit(
                    ui,
                    &p,
                    tr!("Masternode"),
                    &self.service,
                    mono(13., Weight::Medium),
                );
                kv_row_fit(
                    ui,
                    &p,
                    tr!("Your share"),
                    quantity,
                    mono(14., Weight::Medium),
                );
            }
            Step::Review => {
                kv_row_fit(
                    ui,
                    &p,
                    tr!("Masternode"),
                    &self.service,
                    mono(13., Weight::Medium),
                );
                if let Some(r) = &self.review {
                    field_label(ui, &p, tr!("Share refund address"));
                    ui.add(para(
                        &crate::i18n::own(&r.refund_address),
                        14.,
                        Weight::Medium,
                        p.text,
                    ));
                    for (label, amount) in [
                        (tr!("Your share"), r.share),
                        (tr!("Early exit penalty"), -r.penalty),
                        (tr!("Network fee"), -r.fee),
                    ] {
                        kv_row_fit(
                            ui,
                            &p,
                            label,
                            &crate::format::balance(amount),
                            mono(14., Weight::Medium),
                        );
                    }
                    crate::components::divider(ui, &p);
                    kv_row_fit(
                        ui,
                        &p,
                        tr!("Amount to return"),
                        &crate::format::balance(r.refund),
                        mono(19., Weight::SemiBold),
                    );
                    ui.add(para(tr!("The wallet will save the signed transaction to a file. Sending it to the network is a separate action."),13.,Weight::Regular,p.muted));
                } else if self.waiting {
                    ui.spinner();
                }
            }
            Step::Password => {
                if let Some(r) = &self.review {
                    kv_row_fit(
                        ui,
                        &p,
                        tr!("Amount to return"),
                        &crate::format::balance(r.refund),
                        mono(14., Weight::Medium),
                    );
                }
                ui.add(para(
                    tr!("Confirm the signature with your wallet password."),
                    14.,
                    Weight::Regular,
                    p.text,
                ));
                field_label(ui, &p, tr!("Wallet password"));
                text_field_secret(
                    ui,
                    &p,
                    "shared-exit-password",
                    &mut self.password,
                    "",
                    FieldKind::Password,
                    |_| {},
                );
            }
            Step::Saved => {
                ui.add(para(
                    tr!("The transaction is ready to check. It has not been sent."),
                    14.,
                    Weight::Regular,
                    p.text,
                ));
                if let Some(name) = self.destination.as_ref().and_then(|p| p.file_name()) {
                    ui.label(crate::i18n::own(&name.to_string_lossy()));
                }
            }
            Step::Closed => {}
        }
    }

    fn draw_card(&mut self, ui: &mut Ui, a: &mut Assets, cx: &mut Ctx, quantity: &str) {
        let p = a.p;
        let title = match self.step {
            Step::Share => tr!("Your share"),
            Step::Review => tr!("Review exit terms"),
            Step::Password => tr!("Sign exit"),
            Step::Saved => tr!("Signed file saved"),
            Step::Closed => return,
        };
        ui.horizontal_wrapped(|ui| {
            ui.add(para(title, 19., Weight::SemiBold, p.text));
            word_chip(ui, &p, "Testnet", p.accent, true);
        });
        ui.add_space(12.);
        self.draw_step(ui, a, quantity);
        if let Some(error) = &self.error {
            ui.add(para(error, 13., Weight::Regular, p.danger));
        }
        ui.add_space(12.);
        crate::components::divider(ui, &p);
        crate::components::button_row(ui, |ui| {
            if self.step == Step::Share {
                if button(ui, a, tr!("Prepare exit"), ButtonKind::Primary, None).clicked() {
                    self.request_review(cx);
                }
                return;
            }
            if self.step == Step::Saved {
                if button(ui, a, tr!("Back to share"), ButtonKind::Secondary, None).clicked() {
                    self.step = Step::Share;
                    self.review = None;
                    self.destination = None;
                }
                return;
            }
            if button(ui, a, tr!("Back"), ButtonKind::Ghost, None).clicked() {
                if self.step == Step::Password {
                    self.step = Step::Review;
                    self.password = Default::default();
                    self.picking = None;
                    self.destination = None;
                    self.error = None;
                    self.waiting = false;
                    self.ask = ticket();
                } else {
                    self.step = Step::Share;
                    self.waiting = false;
                    self.error = None;
                    self.review = None;
                }
                return;
            }
            if self.step == Step::Review {
                if ui
                    .add_enabled_ui(self.review.is_some(), |ui| {
                        button(ui, a, tr!("Continue"), ButtonKind::Primary, None)
                    })
                    .inner
                    .clicked()
                {
                    self.step = Step::Password;
                }
            } else if ui
                .add_enabled_ui(
                    !self.waiting && self.picking.is_none() && !self.password.is_empty(),
                    |ui| button(ui, a, tr!("Sign and save…"), ButtonKind::Primary, None),
                )
                .inner
                .clicked()
            {
                self.error = None;
                self.picking = Some(crate::backup_file::ask(
                    crate::backup_file::Pick::SharedExit,
                    "shared-exit.hex",
                ));
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_the_current_shared_exit_can_export_the_wallet_reply() {
        let ask = ticket();
        let path =
            std::env::temp_dir().join(format!("evolite-exit-{}-{ask}.hex", std::process::id()));
        let mut flow = Flow {
            step: Step::Password,
            ask,
            waiting: true,
            destination: Some(path.clone()),
            ..Default::default()
        };
        let fixtures: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../evolite-chain/src/testdata/shared_dashd.json"
        ))
        .unwrap();
        let wire = fixtures
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["name"] == "standby_penalty_early")
            .unwrap()["tx"]
            .as_str()
            .unwrap();
        let tx = Ok(SharedExitFile(
            (0..wire.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&wire[i..i + 2], 16).unwrap())
                .collect(),
        ));
        flow.prepared(ask + 1, &tx);
        assert!(flow.waiting && !path.exists());
        flow.prepared(ask, &Err(CoreError::WrongPassword));
        assert!(flow.error.is_some() && !path.exists());
        flow.waiting = true;
        flow.prepared(ask, &tx);
        assert!(flow.step == Step::Saved);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), wire);
        std::fs::remove_file(path).unwrap();
    }
}

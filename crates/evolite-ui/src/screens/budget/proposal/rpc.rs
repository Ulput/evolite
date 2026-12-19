//! Connection settings are ephemeral. Only the core can read a cookie or use credentials.
use super::labels;
use super::layout::*;
use super::proposal_error;
use super::{Pending, ProposalState, Step};
use crate::components::{
    Assets, FieldKind, WrappingOptionCard, checkbox, field_label, segmented, text_field_secret,
    text_width,
};
use crate::context::Ctx;
use crate::secret::Secret;
use crate::theme::{Palette, Weight, sans};
use egui::Ui;
use evolite_api::BudgetProposalError;
use evolite_api::{
    BudgetProposalSubmitState, Command, ProposalRpcAuth, ProposalRpcStatus, ProposalSubmitConfig,
    ProposalSubmitTransport as Mode,
};
use std::net::IpAddr;

#[derive(Default)]
enum Credentials {
    #[default]
    Empty,
    Cookie(Secret<String>),
    Basic {
        username: Secret<String>,
        password: Secret<String>,
    },
}

impl Credentials {
    fn auth(&self) -> Option<ProposalRpcAuth> {
        match self {
            Self::Cookie(path) if !path.is_empty() => Some(ProposalRpcAuth::Cookie {
                path: path.to_password(),
            }),
            Self::Basic { username, password } if !username.is_empty() && !password.is_empty() => {
                Some(ProposalRpcAuth::Basic {
                    username: username.to_password(),
                    password: password.to_password(),
                })
            }
            _ => None,
        }
    }

    fn complete(&self) -> bool {
        match self {
            Self::Empty => false,
            Self::Cookie(path) => !path.is_empty(),
            Self::Basic { username, password } => !username.is_empty() && !password.is_empty(),
        }
    }
}

#[derive(Default)]
pub(super) struct Settings {
    mode: Mode,
    endpoint: Secret<String>,
    credentials: Credentials,
    consent: Option<String>,
    saved: Option<BudgetProposalSubmitState>,
    check: bool,
}

impl From<&BudgetProposalSubmitState> for Settings {
    fn from(saved: &BudgetProposalSubmitState) -> Self {
        let endpoint = saved.rpc_host.clone().unwrap_or_default();
        let credentials = match destination(&endpoint) {
            Destination::RemoteHttps | Destination::RemotePlaintext => Credentials::Basic {
                username: Secret::empty(),
                password: Secret::empty(),
            },
            Destination::Invalid | Destination::Local => Credentials::Cookie(Secret::empty()),
        };
        let mut endpoint_secret = Secret::empty();
        endpoint_secret.expose_mut(|s| *s = endpoint);
        Self {
            mode: saved.transport,
            endpoint: endpoint_secret,
            saved: Some(saved.clone()),
            credentials,
            ..Self::default()
        }
    }
}

#[derive(PartialEq, Eq)]
enum Destination {
    Invalid,
    Local,
    RemoteHttps,
    RemotePlaintext,
}

/// Advisory UI check. The RPC client independently validates the destination before any I/O.
fn destination(raw: &str) -> Destination {
    if raw.len() > 2048
        || raw.contains(['@', '\\', '?', '#', '%'])
        || raw.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Destination::Invalid;
    }
    let https = raw.starts_with("https://");
    let authority = raw
        .strip_prefix("https://")
        .or_else(|| raw.strip_prefix("http://"))
        .unwrap_or(raw);
    let authority = authority.strip_suffix('/').unwrap_or(authority);
    if authority.is_empty() || authority.contains('/') {
        return Destination::Invalid;
    }
    let host = match authority.rsplit_once(':') {
        Some((host, port)) if !authority.ends_with(']') => {
            if !port.bytes().all(|byte| byte.is_ascii_digit())
                || !port.parse::<u16>().is_ok_and(|n| n != 0)
                || host.is_empty()
            {
                return Destination::Invalid;
            }
            host
        }
        _ => authority,
    };
    let address = if let Some(literal) = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
        let Ok(IpAddr::V6(ip)) = literal.parse() else {
            return Destination::Invalid;
        };
        Some(IpAddr::V6(ip))
    } else if host.contains([':', '[', ']']) {
        return Destination::Invalid;
    } else {
        host.parse::<IpAddr>().ok()
    };
    if address.is_some_and(|ip| ip.is_loopback()) {
        Destination::Local
    } else if https {
        Destination::RemoteHttps
    } else {
        Destination::RemotePlaintext
    }
}

impl Settings {
    pub(super) fn choose(&mut self, mode: Mode) {
        self.mode = mode;
        self.changed();
        if mode == Mode::P2p {
            self.credentials = Credentials::Cookie(Secret::empty());
        }
    }

    pub(super) fn request_check(&mut self) {
        self.check = true;
    }

    fn trusted(&self) -> bool {
        self.can_check()
            && self.saved.as_ref().is_some_and(|s| {
                s.transport == self.mode
                    && s.rpc_configured
                    && s.rpc_status == Some(ProposalRpcStatus::Ok)
                    && s.rpc_last_error.is_none()
            })
    }

    fn changed(&mut self) {
        self.saved = None;
        self.check = false;
        self.consent = None;
    }

    fn can_check(&self) -> bool {
        if self.mode == Mode::P2p {
            return false;
        }
        let address = self.endpoint.expose(|s| destination(s));
        let verified_local = address == Destination::Local;
        let verified_remote = address == Destination::RemoteHttps
            && self
                .endpoint
                .expose(|endpoint| self.consent.as_ref() == Some(endpoint))
            && matches!(self.credentials, Credentials::Basic { .. });
        (self
            .saved
            .as_ref()
            .is_some_and(|s| s.rpc_configured && s.transport == self.mode)
            && matches!(address, Destination::Local | Destination::RemoteHttps))
            || ((verified_local || verified_remote) && self.credentials.complete())
    }

    fn config(&self) -> Option<ProposalSubmitConfig> {
        if self.mode == Mode::P2p {
            return Some(ProposalSubmitConfig {
                transport: Mode::P2p,
                rpc_host: None,
                auth: None,
                remote_consent: None,
            });
        }
        if !self.can_check() {
            return None;
        }
        let auth = self.credentials.auth()?;
        Some(ProposalSubmitConfig {
            transport: self.mode,
            rpc_host: Some(self.endpoint.expose(Clone::clone)),
            auth: Some(auth),
            remote_consent: self.consent.clone(),
        })
    }
}

impl ProposalState {
    fn save_config(&mut self, cx: &mut Ctx<'_>, check: bool) {
        if self.pending.is_some() {
            return;
        }
        if self.rpc.mode != Mode::P2p
            && self
                .rpc
                .saved
                .as_ref()
                .is_some_and(|s| s.transport == self.rpc.mode && s.rpc_configured)
        {
            if check {
                self.rpc.request_check();
            } else if self.rpc.trusted() {
                self.step = Step::Form;
                self.rpc = Settings::default();
            }
            return;
        }
        let Some(config) = self.rpc.config() else {
            return;
        };
        let ask = super::next_ask();
        self.error = None;
        self.rpc.credentials = if self.rpc.endpoint.expose(|endpoint| destination(endpoint))
            == Destination::RemoteHttps
        {
            Credentials::Basic {
                username: Secret::empty(),
                password: Secret::empty(),
            }
        } else {
            Credentials::Cookie(Secret::empty())
        };
        self.pending = Some(Pending::SavingConfig { ask, check });
        cx.send(Command::BudgetProposalSetSubmitConfig { ask, config });
    }

    fn check_connection(&mut self, cx: &mut Ctx<'_>) {
        if self.pending.is_none() && std::mem::take(&mut self.rpc.check) {
            let ask = super::next_ask();
            self.error = None;
            self.pending = Some(Pending::CheckingRpc(ask));
            cx.send(Command::BudgetProposalCheckRpc { ask });
        }
    }
}

impl Settings {
    fn choices(&mut self, ui: &mut Ui, a: &mut Assets) {
        let p = a.p;
        heading(ui, &p, labels::SEND_VIA);
        muted(ui, &p, labels::TRANSPORT_EXPLAINED);
        for (mode, detail) in [
            (Mode::P2p, labels::P2P_EXPLAINED),
            (Mode::Rpc, labels::RPC_EXPLAINED),
            (Mode::Auto, labels::AUTO_EXPLAINED),
        ] {
            let option = WrappingOptionCard {
                icon: if self.mode == mode { "check" } else { "circle" },
                title: if mode == Mode::P2p {
                    labels::P2P_DEFAULT
                } else {
                    transport(mode)
                },
                detail,
                selected: self.mode == mode,
                width: ui.available_width(),
            };
            if option.show(ui, a).clicked() && self.mode != mode {
                self.choose(mode);
            }
        }
        egui::CollapsingHeader::new(crate::i18n::t(tr!("How it works")))
            .id_salt("proposal_transport_help")
            .show(ui, |ui| {
                muted(ui, &p, labels::RPC_ECHO_REQUIRED);
            });
        muted(ui, &p, labels::REMOTE_WARNING);
    }

    fn credentials(&mut self, ui: &mut Ui, p: &Palette, external: bool) -> bool {
        field_label(ui, p, labels::AUTHENTICATION);
        let previous = usize::from(matches!(self.credentials, Credentials::Basic { .. }));
        let mut current = previous;
        if external {
            current = 1;
            line(ui, p, labels::RPCUSER_PASSWORD);
        } else {
            segmented(
                ui,
                p,
                &[labels::COOKIE_FILE, labels::RPCUSER_PASSWORD],
                &mut current,
                true,
            );
        }
        if current != previous {
            self.credentials = if current == 1 {
                Credentials::Basic {
                    username: Secret::empty(),
                    password: Secret::empty(),
                }
            } else {
                Credentials::Cookie(Secret::empty())
            };
        }
        let edited = match &mut self.credentials {
            Credentials::Empty => false,
            Credentials::Cookie(path) => {
                field_label(ui, p, labels::COOKIE_FILE);
                let field = text_field_secret(
                    ui,
                    p,
                    "proposal_cookie",
                    path,
                    "",
                    FieldKind::Password,
                    |_| {},
                );
                muted(ui, p, labels::COOKIE_PRIVACY);
                field.changed()
            }
            Credentials::Basic { username, password } => {
                field_label(ui, p, tr!("Username"));
                let login = text_field_secret(
                    ui,
                    p,
                    "proposal_rpc_user",
                    username,
                    "",
                    FieldKind::Password,
                    |_| {},
                );
                field_label(ui, p, tr!("Password"));
                let pass = text_field_secret(
                    ui,
                    p,
                    "proposal_rpc_password",
                    password,
                    "",
                    FieldKind::Password,
                    |_| {},
                );
                login.changed() || pass.changed()
            }
        };
        edited || current != previous
    }

    fn endpoint(&mut self, ui: &mut Ui, a: &mut Assets) -> bool {
        let p = a.p;
        heading(ui, &p, labels::CONNECT_TO_A_CORE_NODE);
        field_label(ui, &p, labels::RPC_URL);
        if text_field_secret(
            ui,
            &p,
            "proposal_rpc_endpoint",
            &mut self.endpoint,
            "",
            FieldKind::Text,
            |_| {},
        )
        .changed()
        {
            self.changed();
            self.credentials = Credentials::Cookie(Secret::empty());
        }
        let destination = self.endpoint.expose(|endpoint| destination(endpoint));
        let external = matches!(
            destination,
            Destination::RemotePlaintext | Destination::RemoteHttps
        );
        if self.credentials(ui, &p, external) {
            self.changed();
        }
        if destination == Destination::Invalid && !self.endpoint.is_empty() {
            danger(
                ui,
                &p,
                tr!("The RPC address was rejected. Use another address."),
            );
        } else if destination == Destination::RemotePlaintext {
            danger(ui, &p, labels::REMOTE_CONSENT_REQUIRED);
        } else if destination == Destination::RemoteHttps && self.saved.is_none() {
            let mut consent = self.consent.is_some();
            checkbox(ui, a, &mut consent, labels::REMOTE_CONSENT);
            self.consent = consent.then(|| self.endpoint.expose(Clone::clone));
        }
        if !self.endpoint.is_empty()
            && self.mode != Mode::P2p
            && self.saved.is_none()
            && !self.credentials.complete()
            && matches!(destination, Destination::Local | Destination::RemoteHttps)
        {
            muted(
                ui,
                &p,
                tr!("The RPC password or cookie is missing. Enter it again."),
            );
        }
        let test = action(ui, a, labels::TEST_CONNECTION, self.can_check());
        if let Some(saved) = &self.saved {
            if let Some(error) = saved.rpc_last_error {
                danger(ui, &p, &proposal_error(&error.into()));
            } else if let Some(status) = saved.rpc_status {
                self.status(ui, &p, status);
            }
        }
        muted(ui, &p, labels::CHECK_RPC_BEFORE_SENDING);
        test
    }

    fn status(&self, ui: &mut Ui, p: &Palette, status: ProposalRpcStatus) {
        let issue = match status {
            ProposalRpcStatus::NotChecked => return,
            ProposalRpcStatus::Ok if self.trusted() => {
                line(ui, p, labels::CONNECTION_VERIFIED);
                return;
            }
            ProposalRpcStatus::Ok => return,
            ProposalRpcStatus::Unavailable => BudgetProposalError::RpcUnavailable,
            ProposalRpcStatus::AuthFailed => BudgetProposalError::RpcAuthFailed,
            ProposalRpcStatus::WrongNetwork => BudgetProposalError::RpcWrongNetwork,
            ProposalRpcStatus::NotSynced => BudgetProposalError::RpcNotSynced,
            ProposalRpcStatus::Unsupported => BudgetProposalError::RpcUnsupported,
        };
        danger(ui, p, &proposal_error(&issue));
    }
}

// The compact transport view gives the endpoint nearly half the row so the
// two authentication choices fit alongside each other.
fn transport_columns(ui: &mut Ui, content: impl FnMut(&mut Ui, bool)) {
    let (ratio, gap, padding): (f32, f32, f32) = if compact(ui) {
        (0.527, 12.0, 13.0)
    } else {
        (0.65, 22.0, 20.0)
    };
    // Match segmented's two on-card labels, padding, track and gap.
    let segment = [labels::COOKIE_FILE, labels::RPCUSER_PASSWORD]
        .iter()
        .map(|label| text_width(ui, label, sans(13.0, Weight::SemiBold)) + 24.0)
        .sum::<f32>()
        + 8.0
        + 4.0;
    let need = segment.ceil() + 2.0 * (padding + 1.0);
    let available = (ui.available_width() - gap).max(1.0);
    split(ui, ratio.min(1.0 - need / available).max(0.0), content);
}

impl ProposalState {
    #[cfg(feature = "dev-tools")]
    pub(super) fn read_only_rpc(&mut self, ui: &mut Ui, a: &mut Assets, cx: &Ctx<'_>) {
        crate::capture::keep_out();
        let p = a.p;
        header(
            ui,
            &p,
            labels::TRANSPORT_AND_RPC,
            tr!("Step 2 of 3 · Transport"),
            &cx.snap.core_budget,
        );
        body(ui, &p, "proposal_read_only_rpc", |ui| {
            line(
                ui,
                &p,
                tr!("This node is read-only and cannot submit the proposal."),
            );
            ui.add_enabled_ui(false, |ui| {
                transport_columns(ui, |ui, first| {
                    panel(ui, &p, |ui| {
                        if first {
                            self.rpc.choices(ui, a);
                        } else {
                            heading(ui, &p, labels::CONNECT_TO_A_CORE_NODE);
                            field_label(ui, &p, labels::RPC_URL);
                            if let Some(host) =
                                &cx.snap.core_budget.proposal_creation.submit.rpc_host
                            {
                                technical(ui, &p, host);
                            }
                            action(ui, a, labels::TEST_CONNECTION, false);
                        }
                    });
                });
            });
        });
        if matches!(
            footer(ui, a, tr!("Cancel"), tr!("Save"), false),
            Press::Back
        ) {
            *self = Self::default();
        }
    }

    pub(super) fn config(&mut self, ui: &mut Ui, a: &mut Assets, cx: &mut Ctx<'_>) {
        crate::capture::keep_out();
        self.check_connection(cx);
        let budget = &cx.snap.core_budget;
        let p = a.p;
        let mut test = false;
        header(
            ui,
            &p,
            labels::TRANSPORT_AND_RPC,
            tr!("Step 2 of 3 · Transport"),
            budget,
        );
        body(ui, &p, "proposal_config", |ui| {
            ui.add_enabled_ui(self.pending.is_none(), |ui| {
                transport_columns(ui, |ui, first| {
                    panel(ui, &p, |ui| {
                        if first {
                            self.rpc.choices(ui, a);
                        } else {
                            test = self.rpc.endpoint(ui, a);
                        }
                    });
                });
            });
            if let Some(issue) = &self.error {
                danger(ui, &p, &proposal_error(issue));
                match issue {
                    BudgetProposalError::RpcAuthFailed => muted(ui, &p, labels::NODE_RESPONSE_HELP),
                    BudgetProposalError::RpcTimeout => muted(ui, &p, labels::RPC_TIMEOUT_HELP),
                    _ => {}
                }
            } else if self.pending.is_some() {
                muted(ui, &p, labels::CHECKING_CONNECTION);
            }
        });
        if test {
            self.save_config(cx, true);
        }
        let ready = self.pending.is_none() && (self.rpc.mode == Mode::P2p || self.rpc.trusted());
        match footer(ui, a, tr!("Cancel"), tr!("Save"), ready) {
            Press::Back => {
                self.invalidate();
                self.rpc = Settings::default();
                self.step = Step::Form;
            }
            Press::Proceed => self.save_config(cx, false),
            Press::None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_numeric_loopback_may_use_a_cookie() {
        for endpoint in ["http://127.0.0.1:19000", "127.1.2.3", "http://[::1]:19998/"] {
            assert!(destination(endpoint) == Destination::Local);
        }
        for endpoint in [
            "http://localhost",
            "http://127.0.0.1.example.org",
            "http://[::ffff:127.0.0.1]",
            "http://192.0.2.1:8123",
        ] {
            assert!(destination(endpoint) == Destination::RemotePlaintext);
        }
        let mut settings = Settings {
            mode: Mode::Rpc,
            endpoint: Secret::new("https://example.invalid:19998".into()),
            credentials: Credentials::Cookie(Secret::new("sample".into())),
            consent: Some("https://example.invalid:19998".into()),
            ..Default::default()
        };
        assert!(settings.config().is_none());
        settings.credentials = Credentials::Basic {
            username: Secret::new("sample".into()),
            password: Secret::new("example".into()),
        };
        assert!(settings.config().is_some());
        settings.endpoint = Secret::new("https://example.invalid:19999".into());
        assert!(settings.config().is_none());
        settings.changed();
        assert!(settings.config().is_none());
    }

    #[test]
    fn endpoint_metadata_cannot_carry_credentials_or_paths() {
        for text in [
            "https://user@example.invalid",
            "http://::1:19998",
            "[127.0.0.1]:19998",
            "[::1]:+19998",
            "http://[::1",
            "https://::1",
            "host:0",
            "host/other",
            "host?x",
            "host#y",
            "host%0a",
            "host x",
        ] {
            assert!(destination(text) == Destination::Invalid);
        }
    }

    #[test]
    fn a_checked_endpoint_stays_checked_until_the_user_edits_it() {
        let mut settings = Settings::from(&BudgetProposalSubmitState {
            transport: Mode::Rpc,
            rpc_configured: true,
            rpc_host: Some("https://example.invalid:19998".into()),
            rpc_status: Some(ProposalRpcStatus::Ok),
            rpc_last_error: None,
        });
        assert!(settings.trusted());
        assert!(matches!(settings.credentials, Credentials::Basic { .. }));
        assert!(settings.credentials.auth().is_none());
        settings.changed();
        assert!(!settings.trusted());
        assert!(!settings.can_check());
    }
}

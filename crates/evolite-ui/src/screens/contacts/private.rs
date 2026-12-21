//! Project the core's contact admission decision onto the list and both dialogs.
use super::*;
use crate::components::{pending_notice, warning_notice};
use crate::screens::Screen;
use evolite_api::{PrivateContactError as Error, PrivateContacts};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Place {
    List,
    Add,
    Answer,
    Legacy,
}

pub(super) fn width(ui: &Ui, outer: f32) -> f32 {
    outer - 56.0
        + if ui.ctx().content_rect().width() >= 1280.0 {
            64.0
        } else {
            0.0
        }
}

pub(super) fn summary(ui: &mut Ui, a: &mut Assets, ready: &PrivateContacts, wallet: &Wallet) {
    let fee = ready
        .fee_duffs
        .and_then(|n| i64::try_from(n).ok())
        .map_or_else(|| "—".into(), |n| amount_as(n, Precision::About));
    let balance = if ready.pool_ready {
        crate::format::balance(wallet.balances.shielded)
    } else {
        "—".into()
    };
    let p = a.p;
    kv_mono(ui, &p, tr!("A write to Platform"), &fee);
    kv_row(
        ui,
        &p,
        tr!("Paid from"),
        tr!("Private pool"),
        sans(13.0, Weight::Medium),
    );
    kv_mono(ui, &p, tr!("In the pool"), &balance);
}

/// A button release cannot approve different terms than the preceding frame.
pub(super) fn review(
    previous: &mut Option<ContactTerms>,
    password: &mut crate::components::SpendPassword,
    terms: &ContactTerms,
    waiting: bool,
) -> bool {
    if waiting || previous.as_ref() == Some(terms) {
        return true;
    }
    password.forget();
    *previous = Some(terms.clone());
    false
}

#[derive(Default)]
pub(super) struct Refusals {
    entries: Vec<Refusal>,
    // Send and Contacts can be replaced independently. Retain the actual
    // public command's pair until its numbered answer arrives.
    submitted: std::collections::BTreeMap<u64, ContactTerms>,
    #[cfg(test)]
    pub(super) clock: Option<std::time::Instant>,
}

struct Refusal {
    terms: ContactTerms,
    error: Error,
    // An unclear public write holds the payer. A PublicPending refusal alone
    // only holds the pair that received it.
    owner_wide: bool,
    at: std::time::Instant,
}

impl Refusals {
    fn now(&self) -> std::time::Instant {
        #[cfg(test)]
        if let Some(now) = self.clock {
            return now;
        }
        std::time::Instant::now()
    }

    pub(super) fn submitted(&mut self, ask: u64, terms: &ContactTerms) {
        if terms.payer == evolite_api::ContactPayer::IdentityCredits {
            self.submitted.insert(ask, terms.clone());
        }
    }

    pub(super) fn waiting(&self, owner: &str, peer: &str) -> bool {
        self.submitted
            .values()
            .any(|t| t.owner == owner && t.peer == peer)
    }

    pub(super) fn finish(&mut self, ask: Option<u64>) -> Option<ContactTerms> {
        self.submitted.remove(&ask?)
    }

    pub(super) fn public_unclear(&mut self, terms: ContactTerms) {
        self.entries.push(Refusal {
            terms,
            error: Error::PublicPending,
            owner_wide: true,
            at: self.now(),
        });
    }

    pub(super) fn record(&mut self, terms: ContactTerms, error: Error) {
        // A changed quote is a warning on the new confirmation, not a hold.
        if error == Error::Changed {
            return;
        }
        self.entries
            .retain(|r| r.owner_wide || r.terms.owner != terms.owner || r.terms.peer != terms.peer);
        self.entries.push(Refusal {
            terms,
            error,
            owner_wide: false,
            at: self.now(),
        });
    }

    pub(super) fn update(&mut self, wallet: &Wallet, ready: &PrivateContacts) {
        let Some(owner) = &wallet.identity else {
            return;
        };
        self.entries.retain(|r| {
            let peer = &r.terms.peer;
            if owner.id != r.terms.owner {
                return true;
            }
            if wallet.contacts.iter().any(|c| {
                &c.identity_id == peer
                    && matches!(c.state, ContactState::Outgoing | ContactState::Established)
            }) {
                return false;
            }
            match r.error {
                // An absent reservation alone says nothing about an ambiguous send.
                Error::Pending | Error::PairHeld => {
                    !ready.released.contains(peer)
                        || ready.held.contains(peer)
                        || ready.channel != ContactsChannel::Private
                        || ready.check(peer, false).is_err()
                }
                Error::PublicPending => true,
                // On a fresh snapshot use its current admission decision.
                _ => ready.channel == ContactsChannel::Unknown,
            }
        });
    }

    fn expire_public(
        &mut self,
        now: std::time::Instant,
        mut repaint: impl FnMut(std::time::Duration),
    ) {
        self.entries.retain(|r| {
            if r.error != Error::PublicPending {
                return true;
            }
            let remaining = std::time::Duration::from_secs(120)
                .saturating_sub(now.saturating_duration_since(r.at));
            if remaining.is_zero() {
                return false;
            }
            repaint(remaining);
            true
        });
    }

    pub(super) fn for_pair(&mut self, ui: &Ui, owner: &str, peer: &str) -> Option<Error> {
        self.expire_public(self.now(), |delay| ui.ctx().request_repaint_after(delay));
        self.entries
            .iter()
            .find(|r| r.terms.owner == owner && (r.owner_wide || r.terms.peer == peer))
            .map(|r| r.error)
    }

    pub(super) fn issue(
        &mut self,
        ui: &Ui,
        ready: &PrivateContacts,
        terms: &ContactTerms,
    ) -> Option<Error> {
        self.for_pair(ui, &terms.owner, &terms.peer).or_else(|| {
            ready
                .check(
                    &terms.peer,
                    terms.payer == evolite_api::ContactPayer::PrivatePool,
                )
                .err()
        })
    }
}

pub(super) fn issue_text(error: Error, place: Place, peer: Option<&str>) -> String {
    use Error::*;
    if place == Place::Legacy
        && matches!(
            error,
            PoolNotReady | NotRestored | RestoreFailed | StoreNotRead | Scan | Persistence
        )
    {
        return tr!("Old request on this network: the answer is public and paid from identity credits, but evolite first has to read private requests and connect the Private pool. Wait for restoration to finish or open the Private pool.").into();
    }
    let text = match error {
        Unsupported | NeedsPrivateReply => tr!(
            "Private requests are not available in this build. Update the app to add contacts or answer requests on this network."
        ),
        NotRestored => tr!(
            "Setting up this wallet's private payments. Contact requests wait until it finishes."
        ),
        RestoreFailed => {
            return format!(
                tr!(
                    "Restoring this wallet's private payments failed: {reason}. Contact requests wait until a restore succeeds."
                ),
                reason = tr!("It did not work")
            );
        }
        StoreNotRead | Scan => tr!("Private requests could not be read. Try syncing again."),
        Changed => tr!("Contact details changed. Review them and confirm again."),
        Persistence => tr!("Private requests were read but not saved. Try syncing again."),
        NeedsFunds => tr!("Not enough in the Private pool to pay for this private request."),
        KeysMissing => tr!("This identity does not have the keys needed for a private request."),
        PoolNotReady if place == Place::Answer => {
            tr!("The Private pool is not connected. Connect it to answer this private request.")
        }
        PoolNotReady => {
            tr!("The Private pool is not connected. Connect it before sending a private request.")
        }
        SeedMismatch => tr!(
            "This wallet's recovery phrase does not match its DashPay keys. The request was not sent and nothing was paid."
        ),
        Network => tr!(
            "The network is unavailable. The request was not sent — check the connection and try again."
        ),
        PairHeld | Pending if peer.is_some() => {
            let to = crate::i18n::own(peer.unwrap_or_default());
            return if place == Place::List {
                format!(
                    tr!(
                        "Private request to {to} is waiting for payment confirmation. Do not pay again — sync to check."
                    ),
                    to = to
                )
            } else {
                format!(
                    tr!(
                        "A private request to {to} is waiting for confirmation. Do not pay again; sync to check before trying again."
                    ),
                    to = to
                )
            };
        }
        PairHeld | Pending | Unresolved => match place {
            Place::Add => tr!(
                "A private request cannot be sent yet: an earlier private payment is still unconfirmed. Sync again to check."
            ),
            Place::Answer | Place::Legacy => tr!(
                "A private request cannot be accepted yet: an earlier private payment is still unconfirmed. Sync again to check."
            ),
            Place::List => tr!(
                "An earlier private payment is still unconfirmed. Sync again to check before sending or accepting requests."
            ),
        },
        PublicPending => tr!(
            "The earlier contact request may still go through: wait two minutes, then try again"
        ),
        Failed => tr!("It did not work"),
    };
    text.into()
}

pub(super) fn progress(ui: &mut Ui, a: &mut Assets, answer: bool) {
    let words = if answer {
        tr!(
            "Sending the answer… Preparing the payment proof, about 30 seconds. Do not close the window — evolite will finish on its own."
        )
    } else {
        tr!(
            "Sending the request… Preparing the payment proof, about 30 seconds. Do not close the window — evolite will finish on its own."
        )
    };
    ui.horizontal_top(|ui| {
        ui.spinner();
        ui.add(crate::components::text_para(&a.p, words, 13.0));
    });
}

pub(super) enum Recovery {
    Stay,
    Close,
    Refresh,
}

impl Recovery {
    pub(super) fn close_dialog(self) -> bool {
        matches!(self, Self::Close)
    }
}

/// Recovery never repeats a spend. The regular scan retains the core's concurrency guard.
pub(super) fn issue(
    ui: &mut Ui,
    a: &mut Assets,
    cx: &mut Ctx,
    error: Error,
    place: Place,
    peer: Option<&str>,
) -> Recovery {
    use Error::*;
    let text = issue_text(error, place, peer);
    match error {
        Pending | PairHeld | Unresolved | PublicPending => pending_notice(ui, a, &text),
        NotRestored => {
            ui.horizontal_top(|ui| {
                ui.spinner();
                ui.add(crate::components::text_para(&a.p, &text, 13.0));
            });
        }
        _ => warning_notice(ui, a, &text),
    }
    let (label, screen) = match error {
        PoolNotReady => (tr!("Open Private pool"), Some(Screen::Shielded)),
        NeedsFunds => (tr!("Top up the Private pool"), Some(Screen::Shielded)),
        KeysMissing => (tr!("Open Identity"), Some(Screen::Identity)),
        Network | RestoreFailed | StoreNotRead | Scan | Failed => (tr!("Try again"), None),
        Persistence | PairHeld | Pending | Unresolved => (tr!("Sync again"), None),
        _ => return Recovery::Stay,
    };
    if button(ui, a, label, ButtonKind::Secondary, None).clicked() {
        if let Some(screen) = screen {
            cx.go(screen);
            return Recovery::Close;
        }
        cx.send(Command::RefreshContacts);
        return Recovery::Refresh;
    }
    Recovery::Stay
}

pub(super) fn channel_problem(c: &Contact) -> Option<String> {
    if c.state != ContactState::Established {
        return None;
    }
    match (c.channel_broken, c.channel_preparing, c.name.as_deref()) {
        (true, _, Some(name)) => Some(format!(tr!("You cannot pay @{} by DashPay yet: their contact request cannot be used for payments. Payments will work again once they send you a new contact request."), crate::i18n::own(name))),
        (true, _, None) => Some(tr!("You cannot pay this contact by DashPay yet: their contact request cannot be used for payments. Payments will work again once they send you a new contact request.").to_owned()),
        (false, true, Some(name)) => Some(format!(tr!("The payment channel to @{} is still being prepared. Sync again in a minute — the contact is fine."), crate::i18n::own(name))),
        (false, true, None) => Some(tr!("No address from the contact's key yet — try again in a minute").to_owned()),
        _ => None,
    }
}

pub(super) fn banners(ui: &mut Ui, a: &mut Assets, cx: &mut Ctx, wallet: &Wallet) {
    let snap = cx.snap;
    let ready = &snap.private_contacts;
    if let Err(error) = ready.check("", false) {
        issue(ui, a, cx, error, Place::List, None);
    }
    for peer in &ready.held {
        let handle = wallet
            .contacts
            .iter()
            .find(|c| &c.identity_id == peer)
            .and_then(|c| c.name.as_ref())
            .map(|name| format!("@{name}"));
        issue(ui, a, cx, Error::PairHeld, Place::List, handle.as_deref());
    }
    for contact in &wallet.contacts {
        if let Some(problem) = channel_problem(contact) {
            if contact.channel_broken {
                warning_notice(ui, a, &problem);
            } else {
                pending_notice(ui, a, &problem);
                if button(ui, a, tr!("Sync again"), ButtonKind::Secondary, None).clicked() {
                    cx.send(Command::RefreshContacts);
                }
            }
        }
    }
}

pub(super) fn already_answered(ui: &mut Ui, a: &mut Assets) -> bool {
    let text = tr!(
        "You already answered this request. Nothing more is paid or sent: the contact is ready."
    );
    Dialog::titled(
        "contact-already-answered",
        "contacts",
        tr!("Accept the request"),
        width(ui, 480.0),
    )
    .show(ui, a, |ui, a, part| {
        if part == Part::Footer {
            return button_row(ui, |ui| {
                button(ui, a, tr!("Close"), ButtonKind::Primary, None).clicked()
            });
        }
        crate::components::confirmed_notice(ui, a, text);
        false
    })
}

pub(super) fn answer_terms(contact: &Contact, fee: Duffs) -> String {
    let who = crate::i18n::own(&shown_name(contact));
    if contact.received_privately {
        format!(
            tr!(
                "Your answer is private: only you and {who} learn you are contacts. It is paid from your Private pool."
            ),
            who = who
        )
    } else {
        format!(
            tr!(
                "{who} becomes a contact: you can pay each other. The answer costs ≈ {fee} of the identity's credits."
            ),
            who = who,
            fee = crate::format::amount(fee)
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn private_contact_only_public_uncertainty_expires_after_two_minutes() {
        let mut refusals = Refusals::default();
        for (peer, error) in [
            ("public", Error::PublicPending),
            ("pending", Error::Pending),
            ("reserved", Error::PairHeld),
        ] {
            refusals.record(
                ContactTerms::new(
                    "owner",
                    peer,
                    ContactsChannel::Private,
                    Some(peer != "public"),
                ),
                error,
            );
        }
        let start = refusals.entries[0].at;
        let mut repaint = None;
        refusals.expire_public(start + Duration::from_secs(119), |d| repaint = Some(d));
        assert_eq!(repaint, Some(Duration::from_secs(1)));
        assert_eq!(refusals.entries.len(), 3);
        refusals.expire_public(start + Duration::from_secs(120), |_| {
            panic!("unexpected timer")
        });
        assert_eq!(
            refusals.entries.iter().map(|r| r.error).collect::<Vec<_>>(),
            [Error::Pending, Error::PairHeld]
        );
    }
}

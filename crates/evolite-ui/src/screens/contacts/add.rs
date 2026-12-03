//! The parts of «Add a contact» (20): the scan, the names suggested, the name asked, the summary,
//! the footer, the field and its answer.

use super::*;

/// A picture dropped on the dialog, then what a scan brought: a name goes into the field as
/// if typed (UC-5); anything else says why and leaves what was typed.
pub(super) fn take_scan(ui: &Ui, adding: &mut AddContact) {
    if let Some(picture) = crate::qr_scan::dropped(ui.ctx()) {
        adding.scanner.start(ui.ctx(), picture);
    }
    if let Some(scanned) = adding.scanner.poll() {
        match name_from_qr(&scanned) {
            Ok(name) => {
                adding.name = name;
                adding.qr_error = None;
            }
            Err(why) => adding.qr_error = why,
        }
    }
}

/// The names suggested while the field has the focus (FEAT-0039): «@» is not needed here;
/// one's own identities are not offered, a contact is tagged and opens its card.
pub(super) fn suggest_names(
    ui: &Ui,
    adding: &mut AddContact,
    wallet: &Wallet,
    asked: &mut Vec<Command>,
) {
    let typing = adding
        .field
        .is_some_and(|id| ui.memory(|m| m.has_focus(id)));
    let typed_name = if typing {
        adding.name.clone()
    } else {
        String::new()
    };
    adding
        .names
        .follow(ui.ctx(), &typed_name, &mut |c| asked.push(c));
    adding.name_rows = if typing {
        crate::components::name_suggest::rank(
            &typed_name,
            crate::components::name_suggest::Place::AddContact,
            &wallet.contacts,
            &wallet.identities,
            adding.names.network(),
        )
    } else {
        Vec::new()
    };
}

/// The name typed, trimmed. A name goes to the core once per change; the answer comes back
/// as an event.
pub(super) fn ask_resolution(adding: &mut AddContact, asked: &mut Vec<Command>) -> String {
    let typed = adding.name.trim().to_string();
    if typed.trim_start_matches('@').len() >= 3 && typed != adding.asked {
        asked.push(Command::ResolveName {
            name: typed.clone(),
        });
        adding.asked = typed.clone();
        adding.resolution = None;
        adding.asked_at = Some(std::time::Instant::now());
    }
    typed
}

/// «Add a contact»'s summary over the password: the write's fee, who pays it, the credits now
/// and after, and the large-spend tick.
pub(super) fn add_summary(
    ui: &mut Ui,
    a: &mut Assets,
    password: &mut crate::components::SpendPassword,
    fee: Duffs,
    me: &str,
    credits: crate::components::Credits,
) {
    let p = a.p;
    let value = mono(13.0, Weight::Medium);
    kv_row(
        ui,
        &p,
        tr!("A write to Platform"),
        &format!("≈ {}", crate::format::amount(fee)),
        value.clone(),
    );
    kv_row(
        ui,
        &p,
        tr!("Paid by"),
        &format!(tr!("{me} · credits"), me = me),
        value,
    );
    // FEAT-0057 П3: what the credits are now and after this write.
    crate::components::credits_after(ui, a, me, credits, crate::components::Charge::About(fee));
    // FEAT-0004 FR-7: the large-spend tick with what it agrees to.
    password.summary_tick(ui, &p);
}

/// «Add a contact»'s footer: the request's error, the password, what becomes public, «Cancel»
/// and «Send the request» (which sets `send`). Returns whether «Cancel» was pressed.
#[allow(clippy::too_many_arguments)]
pub(super) fn add_footer(
    ui: &mut Ui,
    a: &mut Assets,
    password: &mut crate::components::SpendPassword,
    result: &Option<Result<(), CoreError>>,
    ask: bool,
    found_ready: bool,
    waiting: bool,
    send: &mut bool,
) -> bool {
    let p = a.p;
    if let Some(Err(e)) = result
        && !password.is_wrong()
    {
        crate::components::error_notice(
            ui,
            a,
            &contact_error(e),
            crate::text::error_details(e).as_deref(),
        );
    }
    let entered = password.field(ui, &p, "add-contact-password", ask);
    public_line(
        ui,
        a,
        tr!(
            "The request, and the fact that you are contacts, are visible to everyone and can't be deleted. The addresses for payments between you are hidden."
        ),
    );
    let ready = found_ready && !waiting && password.ready(ask);
    let mut close = false;
    button_row(ui, |ui| {
        if button(ui, a, tr!("Cancel"), ButtonKind::Ghost, None).clicked() {
            close = true;
        }
        let label = if waiting {
            tr!("Sending…")
        } else {
            tr!("Send the request")
        };
        if button_enabled(ui, a, label, ButtonKind::Primary, None, ready).clicked()
            || (entered && ready)
        {
            *send = true;
        }
    });
    // A picture dragged over the dialog: the overlay covers it (Figma 10).
    if crate::qr_scan::dragging_picture(ui.ctx()) {
        crate::components::drop_overlay(ui.ctx(), a, ui.min_rect().expand(12.0));
    }
    close
}

/// «Name in DPNS»: the field with its QR button, the names suggested under it, and a QR's
/// error. Returns the identity whose card to open when a contact was chosen (AC-A7).
pub(super) fn name_field(
    ui: &mut Ui,
    a: &mut Assets,
    adding: &mut AddContact,
    asked: &mut Vec<Command>,
) -> Option<String> {
    let p = a.p;
    let mut open_card = None;
    ui.spacing_mut().item_spacing.y = 6.0;
    field_label(ui, &p, tr!("Name in DPNS"));
    // FEAT-0039: the list's keys go before the field's.
    let field = ui.make_persistent_id("add-contact-name");
    adding.field = Some(field);
    let rows = std::mem::take(&mut adding.name_rows);
    let mut chosen = adding.names.keys(ui, field, &rows);
    let scanner = &mut adding.scanner;
    let typed = text_field(
        ui,
        &p,
        "add-contact-name",
        &mut adding.name,
        tr!("@name"),
        FieldKind::Text,
        |ui| {
            crate::components::qr_button(ui, a, "add-contact", scanner);
        },
    );
    if typed.changed() {
        adding.qr_error = None;
    }
    let now_typed = adding.name.clone();
    let mut draw = |c| asked.push(c);
    if let Some(row) = adding
        .names
        .show(ui, a, field, &now_typed, &rows, &mut draw)
    {
        chosen = Some(row);
    }
    if let Some(row) = chosen {
        // A contact already: its card, not a new request (AC-A7).
        if row.tag == crate::components::name_suggest::Tag::Contact {
            open_card = Some(row.identity_id.clone());
        }
        adding.names.choose(&mut adding.name, &row);
        adding.qr_error = None;
    }
    adding.name_rows = rows;
    if let Some(why) = adding.qr_error {
        crate::components::qr_note(ui, a, &crate::components::QrNote::Error(why));
    }
    open_card
}

/// What the name typed leads to: the profile found and whether a request can go to it, or why
/// not, or that it is still being looked up. Returns whether the request can go.
pub(super) fn name_answer(
    ui: &mut Ui,
    a: &mut Assets,
    adding: &AddContact,
    found: &Option<ResolvedName>,
    typed: &str,
    wallet: &Wallet,
    asked: &mut Vec<Command>,
) -> bool {
    let p = a.p;
    let mut ready = false;
    match (&adding.resolution, found) {
        (_, Some(found)) => {
            let is_self = wallet
                .identity
                .as_ref()
                .is_some_and(|i| i.id == found.identity_id);
            found_box(ui, a, found, asked);
            match (is_self, found.contact) {
                (true, _) => notice(ui, a, "info", p.muted, tr!("This is you.")),
                (false, Some(ContactState::Established)) => notice(
                    ui,
                    a,
                    "confirmed",
                    p.accent,
                    tr!("Already in your contacts."),
                ),
                (false, Some(ContactState::Outgoing)) => notice(
                    ui,
                    a,
                    "pending",
                    p.muted,
                    tr!("Your request has been sent — waiting for the answer."),
                ),
                (false, Some(ContactState::Incoming)) => notice(
                    ui,
                    a,
                    "info",
                    p.muted,
                    tr!(
                        "This person already sent you a request: accept it in the “Requests” list."
                    ),
                ),
                (false, None) => ready = true,
            }
        }
        (Some(Err(e)), None) if adding.asked == typed => {
            let (why, typo) = name_problem(e);
            ui.label(txt(
                &why,
                12.0,
                Weight::Regular,
                if typo { p.danger } else { p.muted },
            ));
        }
        // One or two letters are not asked about: say why "Send" stays off, as the Send
        // screen does for `@ab` (BUG-39 №4).
        _ if (1..3).contains(&typed.trim_start_matches('@').len()) => {
            ui.label(txt(
                tr!("This is not a Dash name: 3–63 letters, digits and hyphens"),
                12.0,
                Weight::Regular,
                p.danger,
            ));
        }
        _ if typed.trim_start_matches('@').len() >= 3 => {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_secs(1));
            ui.label(txt(
                text::name_waiting(adding.asked_at),
                12.0,
                Weight::Regular,
                p.muted,
            ));
        }
        _ => {}
    }
    ready
}

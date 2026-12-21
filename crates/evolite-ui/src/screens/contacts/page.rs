//! The parts of the Contacts page: its header buttons, the search, the intro, the empty and
//! nothing-found states, «How it works» and the dialogs it opens.

use super::*;
use crate::components::{primary_if, semibold_txt};

/// The page header's «Add a contact» and «My QR», each off with its reason when it cannot act.
pub(super) fn header_buttons(
    ui: &mut Ui,
    a: &mut Assets,
    wallet: &Wallet,
    state: &mut ContactsState,
) {
    let has_identity = wallet.identity.is_some();
    // П2 (R-2.2): without DashPay's keys of this wallet a request
    // cannot go.
    let dashpay = wallet.identity.as_ref().is_some_and(|id| !keys_missing(id));
    let why = if has_identity {
        tr!("First add the DashPay keys")
    } else {
        tr!("An identity is needed first: it signs the request")
    };
    if primary_if(ui, a, tr!("Add a contact"), has_identity && dashpay)
        .on_disabled_hover_text(crate::i18n::t(why).into_owned())
        .clicked()
    {
        state.adding = Some(AddContact::default());
        state.result = None;
    }
    let named = wallet.identity.as_ref().and_then(|i| i.name()).is_some();
    if button_enabled(ui, a, tr!("My QR"), ButtonKind::Secondary, None, named)
        .on_disabled_hover_text(
            crate::i18n::t(tr!("An identity with a name is needed first")).into_owned(),
        )
        .clicked()
    {
        state.my_qr = true;
    }
}

/// Whether the search is offered for `count` requests and contacts, and what is typed in it.
/// П4: from 9 requests and contacts together, a search over what the snapshot has
/// (R-4.1); kept only while this screen is drawn, for this identity (R-4.4, A4.4).
pub(super) fn search_query(
    ui: &Ui,
    state: &mut ContactsState,
    wallet: &Wallet,
    count: usize,
) -> (bool, String) {
    let pass = ui.ctx().cumulative_pass_nr();
    let me = wallet.identity.as_ref().map(|i| i.id.clone());
    if state.search_for != me || pass > state.search_seen + 1 {
        state.search.clear();
        state.search_for = me;
    }
    state.search_seen = pass;
    let searchable = count >= SEARCH_FROM;
    let query = state.search.trim().to_owned();
    (searchable, query)
}

/// The rows the search keeps: all of them when nothing is searched.
pub(super) fn matching<'w>(all: &[&'w Contact], searching: bool, query: &str) -> Vec<&'w Contact> {
    all.iter()
        .copied()
        .filter(|c| !searching || contact_matches(c, query))
        .collect()
}

/// Above the lists: what DashPay contacts are, what they still need, and the last request's
/// error.
pub(super) fn intro(
    ui: &mut Ui,
    a: &mut Assets,
    cx: &mut Ctx,
    wallet: &Wallet,
    state: &mut ContactsState,
) {
    let p = a.p;
    let channel = cx.snap.private_contacts.channel;
    let intro = match channel {
        ContactsChannel::Private => tr!(
            "DashPay contacts: old public requests and new private ones are in one list. A private request is paid from your Private pool; each payment goes to a new address from the contact's keys."
        ),
        ContactsChannel::Unknown => tr!("Contact request"),
        ContactsChannel::Public => tr!(
            "DashPay contacts: you exchanged requests. The requests themselves are public; the payment keys inside them are encrypted. Each payment goes to a new address from the contact's keys. A request is a write to Platform paid for by the identity's credits."
        ),
    };
    ui.add(crate::components::muted_para(&p, intro, 14.0).line_height(21.0));
    private::banners(ui, a, cx, wallet);
    // П2: what contacts need, in place of K7's card and 's warning; the
    // list stays under it, its buttons off without the keys (R-2.2).
    state.keys_missing = wallet.identity.as_ref().is_some_and(keys_missing);
    if let Some(id) = wallet.identity.as_ref() {
        needs_block(
            ui,
            a,
            cx,
            id,
            (&mut state.reads_asked, &mut state.read_asked),
        );
    }
    state.forget_not_enough_after_top_up(
        known_credits(wallet),
        wallet.identity.as_ref().map(|i| i.id.as_str()),
    );
    if let Some(Err(e)) = &state.result
        && state.adding.is_none()
        && state.accepting.is_none()
        && !matches!(e, CoreError::PrivateContact(_))
    {
        crate::components::error_notice(
            ui,
            a,
            &contact_error(e),
            crate::text::error_details(e).as_deref(),
        );
    }
}

/// UC-4.3: «No contacts match …», and «Find @… in DPNS» when what is typed can be a name.
pub(super) fn nothing_found(ui: &mut Ui, a: &mut Assets, state: &mut ContactsState, query: &str) {
    let bare = query.trim_start_matches('@');
    let find = crate::screens::collection::is_dash_name(bare)
        .then(|| format!(tr!("Find @{} in DPNS"), crate::i18n::own(bare)));
    let none = format!(tr!("No contacts match \"{}\""), crate::i18n::own(query));
    if crate::components::empty_line(ui, a, &none, find.as_deref()) {
        state.adding = Some(AddContact {
            name: format!("@{bare}"),
            ..AddContact::default()
        });
    }
}

/// The card in place of an empty list.
pub(super) fn no_contacts_card(ui: &mut Ui, a: &mut Assets, total: f32) {
    let _ = crate::components::EmptyCard {
        icon: None,
        title: None,
        text: tr!("No contacts yet. Add someone by their @name."),
        action: None,
        note: None,
    }
    .show(ui, a, total);
}

/// Three explanations side by side from about 760 px, else one under another. The
/// cards of a row are as tall as the tallest (item 6), as on Apps.
pub(super) fn how_it_works(ui: &mut Ui, a: &mut Assets, channel: ContactsChannel) {
    let p = a.p;
    let spec = crate::components::GridSpec {
        // 3 × 242 + 2 × 16 = 758: three a row from about 760 px, as before.
        min_w: 242.0,
        gap: egui::vec2(16.0, 16.0),
        max_cols: 3,
        balanced: true,
    };
    crate::components::grid(ui, HOW.len(), spec, |ui, i, w, cell| {
        let (icon, title, body) = HOW[i];
        let body = if i == 0 && channel == ContactsChannel::Unknown {
            tr!("Wait for the sync: the masternode lists and the identity are needed.")
        } else if i == 0 && channel == ContactsChannel::Private {
            tr!(
                "New contact requests on this network are private: only you and the person you add see them. They are paid from your Private pool. Old public contacts and requests stay in the list."
            )
        } else {
            body
        };
        cell.card(ui, card(&p, Margin::same(18)), |ui| {
            ui.set_width(inner(w, 18));
            ui.spacing_mut().item_spacing.y = 8.0;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                ui.add(a.icons.icon(icon, p.text, &p, 18.0));
                ui.label(semibold_txt(&p, title, 14.0));
            });
            ui.add(crate::components::muted_para(&p, body, 12.0).line_height(18.0));
        });
    });
}

/// The screen's dialogs, each when asked: add a contact, my QR, accept a request, privacy, a
/// contact's profile. What they ask of the core goes to `asked`.
pub(super) fn contact_dialogs(
    ui: &mut Ui,
    a: &mut Assets,
    cx: &mut Ctx,
    wallet: &Wallet,
    state: &mut ContactsState,
    asked: &mut Vec<Command>,
) {
    if state.adding.is_some() {
        add_contact(ui, a, cx, wallet, state, asked);
    }
    if state.my_qr {
        my_qr(ui, a, wallet, &mut state.my_qr);
    }
    accept_dialog(ui, a, cx, wallet, state, asked);
    if let Some(terms) = &state.already_answered
        && (wallet
            .identity
            .as_ref()
            .is_none_or(|id| id.id != terms.owner)
            || !wallet
                .contacts
                .iter()
                .any(|c| c.identity_id == terms.peer && c.state != ContactState::Outgoing)
            || private::already_answered(ui, a))
    {
        state.already_answered = None;
    }
    privacy_dialog(ui, a, state, cx.snap.private_contacts.channel);
    if let Some(id) = state.profile.clone() {
        match wallet.contacts.iter().find(|c| c.identity_id == id) {
            Some(contact) => profile_dialog(
                ui,
                a,
                contact,
                (&wallet.activity, cx.snap.sync.contacts_rescan),
                cx.now,
                state,
                asked,
            ),
            None => state.profile = None,
        }
    }
}

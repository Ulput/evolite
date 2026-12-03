//! FEAT-0020: changing the identity's keys from K1 — disable a key (the designer's K3), DashPay's
//! pair replaced (K3b), the main key replaced (K4), a key added for a ready purpose (K5). What
//! it does is said before the password; what cannot be done is refused before it, by the same
//! plan the core makes ([`key_plan::plan`]).

use super::*;
use crate::components::{Part, button_row_destructive, error_notice};
use crate::screens::txt;
use evolite_api::key_plan::{self, KeyRequest};
use evolite_api::{IdentityKey, KeyLevel, KeyOwner, KeyPurpose};

/// Which change the dialog makes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChangeKind {
    /// K3: disable key N.
    Disable(u32),
    /// K4.
    ReplaceMaster,
    /// K3b: DashPay's encryption keys replaced as a pair.
    ReplaceDashPay,
    /// K5: a key for a ready purpose, chosen in the dialog.
    Add,
    /// BUG-286, BUG-298: «Add the missing keys»: what other wallets need (the list taken when
    /// the dialog opens, [`KeyChange::missing`]), in one update.
    AddMissing,
    /// BUG-298: the last sign-in key N disabled and a new one added in the same update.
    ReplaceSignIn(u32),
}

/// One key change, from its dialog to the core's answer.
pub struct KeyChange {
    pub(crate) kind: ChangeKind,
    /// K5's choice.
    pub(crate) chosen: Option<KeyRequest>,
    /// [`ChangeKind::AddMissing`]'s keys, as they were missing when it opened: the snapshot that
    /// has them after the answer does not make it «nothing to add».
    pub(crate) missing: Vec<KeyRequest>,
    /// BUG-298: «Disable anyway» chosen over the last sign-in key's warning.
    pub(crate) anyway: bool,
    /// The change's spend (TECH-spend-flow): its password, sent once, its own answer only.
    pub(crate) flow: crate::components::spend_flow::SpendFlow<()>,
    /// AC-T19: «I understand: a disabled key cannot be brought back» — asked when DashPay's pair
    /// would also disable another's encryption keys.
    pub(crate) understood: bool,
    /// This dialog has sent its change once (BUG-184): the plan's refusal is no answer since.
    pub(crate) sent_once: bool,
    pub(crate) result: Option<Result<(), CoreError>>,
}

impl KeyChange {
    pub fn new(kind: ChangeKind) -> Self {
        Self {
            kind,
            chosen: None,
            missing: Vec::new(),
            anyway: false,
            flow: Default::default(),
            understood: false,
            sent_once: false,
            result: None,
        }
    }

    /// K5 with `request` chosen (UC-6, K7 «Enable DashPay»).
    pub fn adding(request: KeyRequest) -> Self {
        let mut change = Self::new(ChangeKind::Add);
        change.chosen = Some(request);
        change
    }

    /// FEAT-0050 A2: whether this change is one Simple mode opens the keys screen for — the
    /// keys that other apps and wallets need, asked from Contacts or Identity: «Enable DashPay»
    /// (K1) and «Add the missing keys» (BUG-286, BUG-298: without them signing in to apps and
    /// NFTs break). Every other key change is Advanced only.
    pub(crate) fn in_simple(&self) -> bool {
        matches!(self.kind, ChangeKind::AddMissing)
            || (matches!(self.kind, ChangeKind::Add) && self.chosen == Some(KeyRequest::DashPay))
    }

    /// BUG-286, BUG-298: «Add the missing keys» for an identity with `keys`.
    pub fn add_missing(keys: &[IdentityKey]) -> Self {
        let mut change = Self::new(ChangeKind::AddMissing);
        // FEAT-0057 П2: with DashPay's pair when DashPay does not work here, in the same update.
        change.missing = key_plan::keys_to_add(keys);
        change
    }

    /// What it asks the core for: the keys added and those disabled. DashPay's pair takes
    /// another's encryption keys with it (AC-T19): DashPay would pick them first; the dialog
    /// sends it only after «I understand».
    pub(crate) fn asked(&self, keys: &[IdentityKey]) -> (Vec<KeyRequest>, Vec<u32>) {
        let (add, mut disable) = match self.kind {
            ChangeKind::Disable(id) => (Vec::new(), vec![id]),
            ChangeKind::ReplaceMaster => (vec![KeyRequest::ReplaceMaster], Vec::new()),
            ChangeKind::ReplaceDashPay => (vec![KeyRequest::DashPay], Vec::new()),
            ChangeKind::Add => (self.chosen.into_iter().collect(), Vec::new()),
            ChangeKind::AddMissing => (self.missing.clone(), Vec::new()),
            ChangeKind::ReplaceSignIn(id) => (vec![KeyRequest::SignIn], vec![id]),
        };
        if add.contains(&KeyRequest::DashPay) {
            disable.extend(key_plan::foreign_encryption(keys));
        }
        (add, disable)
    }

    /// The core's answer, taken only when this dialog asked it (`ask`): whether it was. A
    /// wrong password sent nothing: the form stays, for the right one (R-6).
    pub(crate) fn on_changed(&mut self, ask: Option<u64>, result: Result<(), CoreError>) -> bool {
        if !self.flow.on_done(ask, &result) {
            return false;
        }
        let _ = self.flow.take_result();
        if matches!(result, Err(CoreError::WrongPassword)) {
            self.sent_once = false;
        }
        self.result = Some(result);
        true
    }

    /// BUG-200: this dialog sent its change and the core answered — whatever it said, the
    /// dialog offers no second change: only «Close» and «View the keys». A plan worked out again
    /// on a snapshot that already has the change (the main key now the new one) would be a
    /// second paid change nobody asked for.
    pub(crate) fn answered(&self) -> bool {
        self.sent_once && !self.flow.waiting() && self.result.is_some()
    }
}

/// The answer to a change of keys, in words: a failure says the keys did not change; a change
/// not known to have gone through (TECH-platform-errors, audit Д4) says only that — never
/// «did not change», which it may have.
fn said(e: &CoreError) -> String {
    match e {
        CoreError::Unclear | CoreError::UnclearWhich => text::error_text(e),
        _ => text::failed(tr!("The keys did not change"), e),
    }
}

/// What stops working when `key` is disabled (R-3), in words.
pub(crate) fn stops(key: &IdentityKey) -> String {
    // AC-T19: an encryption key not known to be DashPay's may be another wallet's or an app's data.
    if key.purpose == KeyPurpose::Encryption && !key_plan::is_dashpay(key) {
        return tr!(
            "It may have been added by another wallet or an app — that one may no longer decrypt its data"
        )
        .into();
    }
    match (&key.owner, &key.purpose, key.level) {
        (KeyOwner::App(app), ..) => format!(
            tr!(
                "Signing in to {} and to the sites connected with this key — they need to be connected again"
            ),
            app
        ),
        (_, KeyPurpose::Documents, KeyLevel::High) => tr!(
            "Signing in to apps and sites connected with this key — they need to be connected again"
        )
        .into(),
        (_, KeyPurpose::Documents, KeyLevel::Critical) => {
            tr!("Sending and managing tokens — until you add a new key for tokens").into()
        }
        (_, KeyPurpose::Transfers, _) => {
            tr!("Transferring credits to an address and into the pool").into()
        }
        _ => tr!("Nothing else: transfers, DashPay and tokens use other keys").into(),
    }
}

/// K5's ready purposes: title and what it is for.
fn purpose_words(request: KeyRequest) -> (&'static str, &'static str) {
    match request {
        KeyRequest::Tokens => (
            tr!("For tokens"),
            tr!("Important actions · CRITICAL. Needed to send and manage tokens"),
        ),
        KeyRequest::DashPay => (
            tr!("For DashPay"),
            tr!("A pair: encryption and decryption, bound to DashPay"),
        ),
        KeyRequest::Transfers => (tr!("For credit transfers"), "TRANSFER · CRITICAL"),
        KeyRequest::ReplaceMaster => (tr!("Replace the main key"), "MASTER"),
        KeyRequest::SignIn => (
            tr!("For signing in"),
            tr!("Authentication · HIGH. Signing in to apps and NFTs"),
        ),
        KeyRequest::DashPayDecryption => (
            tr!("For DashPay decryption"),
            tr!("Decryption · MEDIUM, bound to DashPay: other wallets send contact requests to it"),
        ),
    }
}

/// BUG-298: whether this dialog stops at the last sign-in key's warning: disabling it, with
/// neither «Replace with a new one» nor «Disable anyway» chosen yet.
fn warns_last_sign_in(
    change: &KeyChange,
    keys: &[IdentityKey],
    plan: &Result<key_plan::KeyPlan, key_plan::KeyRefusal>,
) -> bool {
    matches!(change.kind, ChangeKind::Disable(_))
        && !change.anyway
        && plan
            .as_ref()
            .is_ok_and(|plan| key_plan::disables_last_sign_in(keys, plan))
}

/// What the dialog works out from the snapshot before it is drawn: the keys asked for, the
/// plan, what is refused or warned about before the password, and the fee.
struct Planned {
    add: Vec<KeyRequest>,
    disable: Vec<u32>,
    /// AC-T19: another's encryption keys disabled with DashPay's pair.
    foreign: Vec<u32>,
    plan: Result<key_plan::KeyPlan, key_plan::KeyRefusal>,
    /// A refusal said before the password.
    refusal: Option<key_plan::KeyRefusal>,
    /// BUG-298: the last sign-in key's warning.
    last_sign_in: bool,
    fee: evolite_api::Duffs,
    /// BUG-183 AC-T4: what the payer has, when it is short of the fee.
    credits_short: Option<evolite_api::Duffs>,
    /// The action button's words, and whether it is a dangerous one.
    act: &'static str,
    danger: bool,
}

/// The dialog of the change in `slot`, over K1, for identity `id` named `me`. Closed on
/// «Cancel» or «Close», on Esc, and when the core says it is done.
pub(super) fn change_dialog(
    ui: &mut Ui,
    a: &mut Assets,
    cx: &mut Ctx,
    slot: &mut Option<KeyChange>,
    id: &Identity,
    me: &str,
) -> bool {
    let Some(change) = slot.as_mut() else {
        return false;
    };
    if matches!(change.result, Some(Ok(()))) {
        *slot = None;
        return false;
    }
    let (add, disable) = change.asked(&id.keys);
    // AC-T19: another's encryption keys go with the pair only after «I understand».
    let foreign: Vec<u32> = if add.contains(&KeyRequest::DashPay) {
        key_plan::foreign_encryption(&id.keys)
    } else {
        Vec::new()
    };
    let plan = key_plan::plan(&id.keys, &add, &disable);
    // BUG-184 p. 3: the plan is refused on the snapshot only before this dialog's first send.
    // After it, a refusal means the snapshot shows the change (the key disabled, the keys there):
    // done, whatever the answer could tell.
    if change.sent_once
        && !change.flow.waiting()
        && matches!(&plan, Err(r) if *r != key_plan::KeyRefusal::Nothing)
    {
        *slot = None;
        return true;
    }
    // A refusal is said before the password; «nothing chosen yet» is not one.
    let refusal = match &plan {
        Err(key_plan::KeyRefusal::Nothing) | Ok(_) => None,
        Err(r) => Some(r.clone()),
    };
    // BUG-298: the last sign-in key: said, and chosen, before the password.
    let last_sign_in = warns_last_sign_in(change, &id.keys, &plan);
    let fee = key_plan::fee(&add, &cx.wallet().fees);
    // BUG-183 AC-T4: credits short of the fee are said before the password (BUG-108's estimate,
    // never below what testnet charged).
    let credits = &cx.wallet().balances;
    let payer_credits = change
        .flow
        .credits(crate::components::Credits::of(cx.wallet()));
    let credits_short = (plan.is_ok() && credits.credits_checked && fee > credits.credits)
        .then_some(credits.credits);
    let (title, icon, act, danger) = dialog_words(change.kind);
    let f = Planned {
        add,
        disable,
        foreign,
        plan,
        refusal,
        last_sign_in,
        fee,
        credits_short,
        act,
        danger,
    };
    let mut switch_to: Option<ChangeKind> = None;
    let closed = crate::components::dialog_with_summary(
        ui,
        a,
        "key-change",
        icon,
        &title,
        480.0,
        |ui, a, part| {
            if part == Part::Summary {
                pinned_summary(ui, a, change, &f, me, payer_credits);
                return false;
            }
            if part == Part::Footer {
                return footer(ui, a, cx, change, id, &f, &mut switch_to);
            }
            body(ui, a, cx, change, id, &f)
        },
    );
    if let Some(kind) = switch_to {
        *slot = Some(KeyChange::new(kind));
    } else if closed {
        // The password goes with the dialog.
        *slot = None;
    }
    false
}

/// The dialog's title, icon, action button and whether that button is a dangerous one.
fn dialog_words(kind: ChangeKind) -> (String, &'static str, &'static str, bool) {
    match kind {
        ChangeKind::Disable(n) => (
            format!(tr!("Disable key {}?"), n),
            "warning",
            tr!("Disable key"),
            true,
        ),
        ChangeKind::ReplaceMaster => (
            tr!("Replace the main key").to_string(),
            "key",
            tr!("Replace key"),
            false,
        ),
        ChangeKind::ReplaceDashPay => (
            tr!("Replace the DashPay pair").to_string(),
            "key",
            tr!("Replace the pair"),
            false,
        ),
        ChangeKind::Add => (tr!("Add a key").to_string(), "key", tr!("Add key"), false),
        ChangeKind::AddMissing => (
            tr!("Add the missing keys").to_string(),
            "key",
            tr!("Add keys"),
            false,
        ),
        ChangeKind::ReplaceSignIn(_) => (
            tr!("Replace the sign-in key").to_string(),
            "key",
            tr!("Replace key"),
            false,
        ),
    }
}

/// BUG-249: what is agreed to, pinned over the password: the keys added and disabled, the tick
/// the button waits for (AC-T19) and the fee. Nothing after the answer or a refusal: nothing is
/// signed then.
fn pinned_summary(
    ui: &mut Ui,
    a: &mut Assets,
    change: &mut KeyChange,
    f: &Planned,
    me: &str,
    payer_credits: crate::components::Credits,
) {
    let p = a.p;
    if !change.answered() && f.refusal.is_none() && !f.last_sign_in {
        ui.spacing_mut().item_spacing.y = 10.0;
        summary(
            ui,
            a,
            change,
            &f.plan,
            (&f.foreign, f.fee, f.credits_short),
            (me, payer_credits),
        );
        // FEAT-0004 FR-7: the large-spend tick with what it agrees to.
        if !change.flow.waiting() {
            change.flow.password.summary_tick(ui, &p);
        }
    }
}

/// The dialog's footer: after the answer, on a refusal, at the last sign-in key's warning, or
/// the password with «Cancel» and the action. Whether the dialog closes.
fn footer(
    ui: &mut Ui,
    a: &mut Assets,
    cx: &mut Ctx,
    change: &mut KeyChange,
    id: &Identity,
    f: &Planned,
    switch_to: &mut Option<ChangeKind>,
) -> bool {
    if change.answered() {
        return answered_buttons(ui, a, cx, id);
    }
    if f.refusal.is_some() {
        return refusal_buttons(ui, a, &f.refusal, switch_to);
    }
    // BUG-298: the replacement first (the architect: the default), then «anyway».
    if f.last_sign_in {
        return last_sign_in_buttons(ui, a, change, switch_to);
    }
    password_footer(ui, a, cx, change, id, f)
}

/// After the answer: «View the keys» and «Close». Whether the dialog closes.
fn answered_buttons(ui: &mut Ui, a: &mut Assets, cx: &mut Ctx, id: &Identity) -> bool {
    let mut close = false;
    button_row(ui, |ui| {
        if button(ui, a, tr!("View the keys"), ButtonKind::Secondary, None).clicked() {
            // K1 under the dialog, read from the network again.
            cx.send(Command::ReadIdentityKeys {
                identity: id.id.clone(),
            });
            close = true;
        }
        if button(ui, a, tr!("Close"), ButtonKind::Primary, None).clicked() {
            close = true;
        }
    });
    close
}

/// On a refusal: «Replace the DashPay pair…» when that is the way, and «Close». Whether the
/// dialog closes.
fn refusal_buttons(
    ui: &mut Ui,
    a: &mut Assets,
    refusal: &Option<key_plan::KeyRefusal>,
    switch_to: &mut Option<ChangeKind>,
) -> bool {
    let mut close = false;
    button_row(ui, |ui| {
        if matches!(refusal, Some(key_plan::KeyRefusal::DashPayOnlyReplaced))
            && button(
                ui,
                a,
                tr!("Replace the DashPay pair…"),
                ButtonKind::Secondary,
                None,
            )
            .clicked()
        {
            *switch_to = Some(ChangeKind::ReplaceDashPay);
        }
        if button(ui, a, tr!("Close"), ButtonKind::Primary, None).clicked() {
            close = true;
        }
    });
    close
}

/// BUG-298: at the last sign-in key's warning: «Cancel», «Disable anyway» and «Replace with a
/// new one». Whether the dialog closes.
fn last_sign_in_buttons(
    ui: &mut Ui,
    a: &mut Assets,
    change: &mut KeyChange,
    switch_to: &mut Option<ChangeKind>,
) -> bool {
    let mut close = false;
    let mut anyway = false;
    button_row(ui, |ui| {
        if button(ui, a, tr!("Cancel"), ButtonKind::Ghost, None).clicked() {
            close = true;
        }
        anyway = button(ui, a, tr!("Disable anyway"), ButtonKind::Secondary, None).clicked();
        if button(
            ui,
            a,
            tr!("Replace with a new one"),
            ButtonKind::Primary,
            None,
        )
        .clicked()
            && let ChangeKind::Disable(n) = change.kind
        {
            *switch_to = Some(ChangeKind::ReplaceSignIn(n));
        }
    });
    // Set on the click only: the footer may be drawn twice in a frame.
    if anyway {
        change.anyway = true;
    }
    close
}

/// The password, the last answer's error, and «Cancel» with the action, which sends the change.
/// Whether the dialog closes.
fn password_footer(
    ui: &mut Ui,
    a: &mut Assets,
    cx: &mut Ctx,
    change: &mut KeyChange,
    id: &Identity,
    f: &Planned,
) -> bool {
    let p = a.p;
    let (act, danger) = (f.act, f.danger);
    let mut close = false;
    // The password is asked for every key change (R-6).
    if !change.flow.waiting() {
        change
            .flow
            .password
            .field(ui, &p, "key-change-password", true);
    }
    if let Some(Err(e)) = change
        .result
        .as_ref()
        .filter(|_| !change.flow.password.is_wrong())
    {
        error_notice(ui, a, &said(e), text::error_details(e).as_deref());
    }
    let ready = f.plan.is_ok()
        && f.credits_short.is_none()
        && change.flow.password.ready(true)
        && !change.flow.waiting()
        && (f.foreign.is_empty() || change.understood);
    let label = if change.flow.waiting() {
        tr!("Changing the keys…")
    } else {
        act
    };
    let mut go = false;
    let mut row = |ui: &mut Ui| {
        if button(ui, a, tr!("Cancel"), ButtonKind::Ghost, None).clicked() {
            close = true;
        }
        let kind = if danger {
            ButtonKind::Danger
        } else {
            ButtonKind::Primary
        };
        go = button_enabled(ui, a, label, kind, None, ready).clicked();
    };
    if danger {
        button_row_destructive(ui, row);
    } else {
        button_row(ui, &mut row);
    }
    if go {
        let op = Spend::UpdateKeys {
            identity: id.id.clone(),
            add: f.add.clone(),
            disable: f.disable.clone(),
        };
        if let Some(command) = change.flow.command(op, true, ()) {
            cx.send(command);
            change.sent_once = true;
            change.result = None;
        }
    }
    close
}

/// The dialog's body: the answer alone after it, a refusal, or what the change does, with the
/// warning about another's encryption keys.
fn body(
    ui: &mut Ui,
    a: &mut Assets,
    cx: &mut Ctx,
    change: &mut KeyChange,
    id: &Identity,
    f: &Planned,
) -> bool {
    let p = a.p;
    ui.spacing_mut().item_spacing.y = 10.0;
    // BUG-200: after the answer, the answer alone — no plan, no fee, nothing to sign.
    if change.answered() {
        if let Some(Err(e)) = &change.result {
            error_notice(ui, a, &said(e), text::error_details(e).as_deref());
        }
        return false;
    }
    if let Some(r) = &f.refusal {
        notice(
            ui,
            a,
            "warning",
            p.accent,
            &evolite_core::key_refusal::words(r),
        );
        return false;
    }
    match change.kind {
        ChangeKind::Disable(n) => {
            if disable_words(ui, a, id, n, f.last_sign_in) {
                return false;
            }
        }
        ChangeKind::ReplaceMaster => replace_master_words(ui, a, &f.plan),
        ChangeKind::ReplaceDashPay => replace_dashpay_words(ui, a, cx, f),
        ChangeKind::AddMissing => add_missing_words(ui, a, &change.missing),
        ChangeKind::ReplaceSignIn(n) => replace_sign_in_words(ui, a, id, n),
        ChangeKind::Add => add_choices(ui, a, change, id),
    }
    // AC-T19: DashPay takes the lowest-numbered encryption key — another's, now. The pair
    // goes with those keys disabled, said and agreed to (R-4).
    if !f.foreign.is_empty() {
        foreign_warning(ui, a, &f.foreign);
    }
    false
}

/// K3: the key, what stops working, and the warning — the last sign-in key's, after which the
/// body stops (whether it did), or that disabling is for good.
fn disable_words(ui: &mut Ui, a: &mut Assets, id: &Identity, n: u32, last_sign_in: bool) -> bool {
    let p = a.p;
    if let Some(key) = id.keys.iter().find(|k| k.id == n) {
        let (purpose, _) = super::keys::key_words(key);
        let which = format!(tr!("Key {}"), key.id);
        ui.label(text(
            &format!(
                "{which} · {purpose} · {} · {}",
                text::key_level(key.level),
                super::keys::owner_words(&key.owner)
            ),
            BODY,
            p.text,
        ));
        ui.label(txt(
            tr!("What stops working"),
            13.0,
            Weight::SemiBold,
            p.text,
        ));
        ui.add(
            crate::components::para(&stops(key), 13.0, Weight::Regular, p.muted).line_height(18.0),
        );
    }
    if last_sign_in {
        notice(
            ui,
            a,
            "warning",
            p.accent,
            tr!(
                "This is the last sign-in key. Without it, signing in to apps and NFTs will not work, and other wallets (for example Dash Desktop Wallet) will not show your contacts."
            ),
        );
        return true;
    }
    notice(
        ui,
        a,
        "warning",
        p.accent,
        tr!(
            "Disabling is for good: the key cannot be turned on again. If one is needed again, add a new key — it takes the next number."
        ),
    );
    false
}

/// K4: how the main key is replaced, and which key changes the keys from now on.
fn replace_master_words(
    ui: &mut Ui,
    a: &mut Assets,
    plan: &Result<key_plan::KeyPlan, key_plan::KeyRefusal>,
) {
    let p = a.p;
    ui.add(
        crate::components::para(
            tr!(
                "evolite derives the new main key from this wallet's phrase. The old one is disabled in the same update — an identity never has a second main key."
            ),
            13.0,
            Weight::Regular,
            p.muted,
        )
        .line_height(18.0),
    );
    if let Ok(plan) = plan {
        let old = plan.disable.first().copied().unwrap_or_default();
        let new = plan.add.first().map_or(0, |k| k.id);
        notice(
            ui,
            a,
            "warning",
            p.accent,
            &format!(
                tr!(
                    "From now on only the new key {} changes the identity's keys. The old key {} is disabled for good. If someone else has this wallet's phrase, replacing does not help: create a new wallet."
                ),
                new, old
            ),
        );
    }
}

/// K3b: how DashPay's pair is replaced, what it means for contacts, and the requests sent again.
fn replace_dashpay_words(ui: &mut Ui, a: &mut Assets, cx: &mut Ctx, f: &Planned) {
    let p = a.p;
    ui.add(
        crate::components::para(
            tr!(
                "DashPay's keys are replaced as a pair: the old ones are disabled and a new pair from this wallet's phrase is added in the same update."
            ),
            13.0,
            Weight::Regular,
            p.muted,
        )
        .line_height(18.0),
    );
    // What changes, as K4 says it (the designer's Must 5), is in the summary.
    notice(
        ui,
        a,
        "warning",
        p.accent,
        tr!(
            "You will not be able to pay contacts whose requests point to the old key until they send you a new request."
        ),
    );
    // FEAT-0020-resend R-1–R-3: the requests sent again after it, and their fee.
    if f.plan.is_ok() {
        super::resend::before_password(ui, a, cx.wallet(), f.fee);
    }
}

/// BUG-286, BUG-298: what «Add the missing keys» does, and each missing purpose.
fn add_missing_words(ui: &mut Ui, a: &mut Assets, missing: &[KeyRequest]) {
    let p = a.p;
    ui.add(
        crate::components::para(
            tr!(
                "evolite derives the keys from this wallet's phrase and adds them in one update. Other wallets (for example Dash Desktop Wallet) then see the identity as ready, contacts included."
            ),
            13.0,
            Weight::Regular,
            p.muted,
        )
        .line_height(18.0),
    );
    for request in missing {
        let (name, about) = purpose_words(*request);
        ui.label(txt(name, 13.0, Weight::SemiBold, p.text));
        ui.add(crate::components::para(about, 12.0, Weight::Regular, p.muted).line_height(16.0));
    }
}

/// BUG-298: how the sign-in key `n` is replaced, and what stops working with the old one.
fn replace_sign_in_words(ui: &mut Ui, a: &mut Assets, id: &Identity, n: u32) {
    let p = a.p;
    ui.add(
        crate::components::para(
            tr!(
                "evolite derives the new sign-in key from this wallet's phrase. The old one is disabled in the same update."
            ),
            13.0,
            Weight::Regular,
            p.muted,
        )
        .line_height(18.0),
    );
    if let Some(key) = id.keys.iter().find(|k| k.id == n) {
        ui.add(
            crate::components::para(&stops(key), 13.0, Weight::Regular, p.muted).line_height(18.0),
        );
    }
}

/// K5: the key's next number and the ready purposes to choose from.
fn add_choices(ui: &mut Ui, a: &mut Assets, change: &mut KeyChange, id: &Identity) {
    let p = a.p;
    let next = id.keys.iter().map(|k| k.id + 1).max().unwrap_or(0);
    let said = format!(
        tr!("evolite derives the key from this wallet's phrase with the next number — {}."),
        next
    );
    ui.add(crate::components::para(&said, 13.0, Weight::Regular, p.muted).line_height(18.0));
    for request in [
        KeyRequest::Tokens,
        KeyRequest::DashPay,
        KeyRequest::Transfers,
    ] {
        let (name, about) = purpose_words(request);
        let has = key_plan::has(&id.keys, request);
        let chosen = change.chosen == Some(request) && !has;
        // A taken one says so on a line of its own under its words (two translated
        // pieces glued together would read wrong in Arabic).
        let note = has.then_some(tr!("This identity has one already"));
        let resp = purpose_row(ui, a, name, about, note, chosen);
        if resp.clicked() && !has {
            change.chosen = Some(request);
            change.result = None;
        }
    }
}

/// AC-T19: DashPay's pair would disable another's encryption keys `foreign`, said.
fn foreign_warning(ui: &mut Ui, a: &mut Assets, foreign: &[u32]) {
    let p = a.p;
    let list = foreign
        .iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(", ");
    notice(
        ui,
        a,
        "warning",
        p.accent,
        &format!(
            tr!(
                "DashPay takes the encryption key with the lowest number. Now that is key {} of another wallet or an app — contacts would not work here. Enabling DashPay adds this wallet's pair and disables {}. That wallet or app may lose access to its encrypted data."
            ),
            foreign[0], list
        ),
    );
}

/// BUG-249: the change's summary, pinned over the password: what is disabled and what is added,
/// as K4 says it (the designer's Must 5), the tick that agrees to disabling another's keys
/// (AC-T19, R-4), and the fee with who pays it — or that the credits are short (BUG-183).
#[allow(
    clippy::too_many_lines,
    reason = "kept as one piece when the rule came in (TECH-quality-stage1); split it when it next changes"
)]
fn summary(
    ui: &mut Ui,
    a: &mut Assets,
    change: &mut KeyChange,
    plan: &Result<key_plan::KeyPlan, key_plan::KeyRefusal>,
    (foreign, fee, credits_short): (&[u32], evolite_api::Duffs, Option<evolite_api::Duffs>),
    (me, payer_credits): (&str, crate::components::Credits),
) {
    let p = a.p;
    let list = |ids: &mut dyn Iterator<Item = u32>| {
        ids.map(|id| id.to_string()).collect::<Vec<_>>().join(", ")
    };
    if let Ok(plan) = plan {
        match change.kind {
            ChangeKind::Disable(_) => {}
            ChangeKind::ReplaceMaster => {
                let old = plan.disable.first().copied().unwrap_or_default();
                let new = plan.add.first().map_or(0, |k| k.id);
                kv_row(
                    ui,
                    &p,
                    tr!("Is disabled"),
                    &format!(tr!("{} · main · MASTER"), old),
                    style(UI),
                );
                kv_row(
                    ui,
                    &p,
                    tr!("Is added"),
                    &format!(tr!("{} · main · MASTER · from the phrase"), new),
                    style(UI),
                );
            }
            ChangeKind::ReplaceDashPay => {
                kv_row(
                    ui,
                    &p,
                    tr!("Is disabled"),
                    &list(&mut plan.disable.iter().copied()),
                    style(UI),
                );
                kv_row(
                    ui,
                    &p,
                    tr!("Is added"),
                    &format!(
                        tr!("{} · from the phrase"),
                        list(&mut plan.add.iter().map(|k| k.id))
                    ),
                    style(UI),
                );
            }
            // Each missing purpose with its keys' numbers and level, in order: DashPay's pair is
            // two keys (FEAT-0057 П2), the others one.
            ChangeKind::AddMissing => {
                let mut added = plan.add.iter();
                let keys = change
                    .missing
                    .iter()
                    .filter_map(|r| {
                        let mine: Vec<_> = added.by_ref().take(r.keys()).collect();
                        let first = mine.first()?;
                        Some(format!(
                            "{} · {} · {}",
                            list(&mut mine.iter().map(|k| k.id)),
                            purpose_words(*r).0,
                            text::key_level(first.level)
                        ))
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                crate::components::kv_row_fit(ui, &p, tr!("Is added"), &keys, style(UI));
            }
            ChangeKind::ReplaceSignIn(old) => {
                let new = plan.add.first().map_or(0, |k| k.id);
                kv_row(
                    ui,
                    &p,
                    tr!("Is disabled"),
                    &format!(tr!("{} · sign-in · HIGH"), old),
                    style(UI),
                );
                kv_row(
                    ui,
                    &p,
                    tr!("Is added"),
                    &format!(tr!("{} · sign-in · HIGH · from the phrase"), new),
                    style(UI),
                );
            }
            // The chosen purpose with its keys' numbers and levels, and another's encryption
            // keys disabled with DashPay's pair (AC-T19).
            ChangeKind::Add => {
                if let Some(request) = change.chosen {
                    let keys = plan
                        .add
                        .iter()
                        .map(|k| format!("{} · {}", k.id, text::key_level(k.level)))
                        .collect::<Vec<_>>()
                        .join(", ");
                    crate::components::kv_row_fit(
                        ui,
                        &p,
                        tr!("Is added"),
                        &format!("{} · {keys}", purpose_words(request).0),
                        style(UI),
                    );
                }
                if !plan.disable.is_empty() {
                    kv_row(
                        ui,
                        &p,
                        tr!("Is disabled"),
                        &list(&mut plan.disable.iter().copied()),
                        style(UI),
                    );
                }
            }
        }
    }
    // AC-T19: the pair goes with another's keys disabled only after «I understand».
    if !foreign.is_empty() {
        crate::components::checkbox(
            ui,
            a,
            &mut change.understood,
            tr!("I understand: a disabled key cannot be brought back"),
        );
    }
    if plan.is_ok() {
        kv_row(
            ui,
            &p,
            tr!("Fee, in credits, roughly"),
            &format!("≈ {}", crate::format::amount(fee)),
            crate::theme::mono(13.0, Weight::Medium),
        );
        kv_row(
            ui,
            &p,
            tr!("Pays"),
            &format!(tr!("{} · credits"), me),
            style(UI),
        );
        // FEAT-0057 П3: the credits now and after the change, by the fee above.
        crate::components::credits_after(
            ui,
            a,
            me,
            payer_credits,
            // R-3.3: a key's fee with its margin (`KEY_ADD_*`) is an upper bound.
            crate::components::Charge::AtMost(fee),
        );
        if let Some(has) = credits_short {
            ui.label(text(
                &format!(
                    tr!("Not enough credits: ≈ {} needed, {} has {}."),
                    crate::format::amount(fee),
                    crate::i18n::own(me),
                    crate::format::amount(has)
                ),
                SMALL,
                p.danger,
            ));
        }
    }
}

/// One of K5's ready purposes (the designer's frame): a radio, the title in Inter 13 SemiBold
/// and what it is for in Inter 12 muted. `note`: why it cannot be chosen — then it is dimmed.
fn purpose_row(
    ui: &mut Ui,
    a: &mut Assets,
    title: &str,
    about: &str,
    note: Option<&str>,
    chosen: bool,
) -> egui::Response {
    let p = a.p;
    let enabled = note.is_none();
    let width = ui.available_width();
    let words = width - 16.0 - 20.0 - 12.0 - 16.0;
    let small = crate::theme::sans(12.0, Weight::Regular);
    // A purpose that cannot be chosen: everything at about 45 % (the designer).
    let dim = |c: egui::Color32| if enabled { c } else { c.gamma_multiply(0.45) };
    let ink = dim(p.text);
    let muted = dim(p.muted);
    let layout = |s: &str, font: egui::FontId, color| {
        ui.painter().layout(
            crate::components::lines(ui.ctx(), s, &font, words),
            font,
            color,
            words,
        )
    };
    let mut lines = vec![
        layout(title, crate::theme::sans(13.0, Weight::SemiBold), ink),
        layout(about, small.clone(), muted),
    ];
    if let Some(note) = note {
        lines.push(layout(note, small, muted));
    }
    let gap = 2.0;
    let words_h: f32 =
        lines.iter().map(|g| g.size().y).sum::<f32>() + gap * (lines.len() - 1) as f32;
    let (rect, resp) = ui.allocate_exact_size(
        egui::vec2(width, 14.0 + words_h + 14.0),
        if enabled {
            egui::Sense::click()
        } else {
            egui::Sense::hover()
        },
    );
    crate::components::named_choice(&resp, egui::WidgetType::RadioButton, chosen, title);
    ui.painter().rect(
        rect,
        CornerRadius::same(10),
        if chosen { p.raised } else { p.bg },
        egui::Stroke::new(1.0, if chosen { p.ink } else { p.line }),
        egui::StrokeKind::Inside,
    );
    let dot = egui::pos2(
        rect.left() + 16.0 + 10.0,
        rect.top() + 14.0 + lines[0].size().y / 2.0,
    );
    ui.painter()
        .circle_stroke(dot, 8.0, egui::Stroke::new(1.5, dim(p.ink)));
    if chosen {
        ui.painter().circle_filled(dot, 4.0, p.ink);
    }
    let x = rect.left() + 16.0 + 20.0 + 12.0;
    let mut y = rect.top() + 14.0;
    for g in lines {
        let h = g.size().y;
        ui.painter().galley(egui::pos2(x, y), g, ink);
        y += h + gap;
    }
    if enabled {
        resp.on_hover_cursor(CursorIcon::PointingHand)
    } else {
        resp
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use evolite_api::KeyKind;

    /// TECH-platform-errors (audit Д4): a change not known to have gone through is not said as
    /// «The keys did not change»; a refusal is. Mutant: `text::failed` for every answer.
    #[test]
    fn a_change_not_known_is_not_said_as_not_done() {
        assert!(!said(&CoreError::Unclear).contains("did not change"));
        assert!(said(&CoreError::Unclear).contains("Could not find out"));
        assert!(said(&CoreError::NotEnough).contains("The keys did not change"));
    }

    fn key(id: u32, level: KeyLevel, purpose: KeyPurpose, owner: KeyOwner) -> IdentityKey {
        IdentityKey {
            id,
            level,
            purpose,
            kind: KeyKind::Ecdsa,
            decrypts: false,
            disabled_at: None,
            bound_to: None,
            owner,
        }
    }

    /// R-3: what disabling a key stops is said for that key.
    #[test]
    fn what_stops_is_said_for_each_key() {
        let app = key(
            3,
            KeyLevel::High,
            KeyPurpose::Documents,
            KeyOwner::App("Yappr".into()),
        );
        assert!(stops(&app).contains("Yappr"));
        let tokens = key(2, KeyLevel::Critical, KeyPurpose::Documents, KeyOwner::This);
        assert!(stops(&tokens).contains("tokens"));
        let transfers = key(3, KeyLevel::Critical, KeyPurpose::Transfers, KeyOwner::This);
        assert!(stops(&transfers).contains("credits"));
        let medium = key(7, KeyLevel::Medium, KeyPurpose::Documents, KeyOwner::Other);
        assert!(stops(&medium).starts_with("Nothing else"));
    }

    /// Each dialog asks the core for its own change; a wrong password keeps the dialog.
    #[test]
    fn each_change_asks_for_its_own() {
        assert_eq!(
            KeyChange::new(ChangeKind::Disable(3)).asked(&[]),
            (vec![], vec![3])
        );
        assert_eq!(
            KeyChange::new(ChangeKind::ReplaceMaster).asked(&[]),
            (vec![KeyRequest::ReplaceMaster], vec![])
        );
        assert_eq!(
            KeyChange::adding(KeyRequest::DashPay).asked(&[]),
            (vec![KeyRequest::DashPay], vec![])
        );
        assert_eq!(KeyChange::new(ChangeKind::Add).asked(&[]), (vec![], vec![]));
        let mut change = KeyChange::new(ChangeKind::ReplaceMaster);
        let Some(evolite_api::Command::Spend { ask, .. }) = change.flow.command(
            evolite_api::Spend::UpdateKeys {
                identity: "id".into(),
                add: vec![KeyRequest::ReplaceMaster],
                disable: vec![],
            },
            true,
            (),
        ) else {
            panic!("sent");
        };
        assert!(
            !change.on_changed(Some(ask + 1), Err(CoreError::WrongPassword)),
            "another's"
        );
        assert!(change.on_changed(Some(ask), Err(CoreError::WrongPassword)));
        assert!(change.flow.password.is_wrong() && !change.flow.waiting());
    }
}

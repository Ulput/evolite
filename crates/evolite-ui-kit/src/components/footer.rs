//! The footer most dialogs end with: «Cancel» and one action, right-aligned.
//!
//! Drawn by the same row of buttons as before ([`button_row`], [`button_row_spend`],
//! [`button_row_destructive`]), so the keyboard rules of each kind of row hold as they are
//! described there: which button has the focus first, what Enter does, the wait before a spend
//! takes a key.

use super::{
    Assets, ButtonKind, button_enabled, button_row, button_row_destructive, button_row_spend,
    primary_if,
};
use egui::Ui;

/// What the person pressed in a [`DialogFooter`] this frame.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Pressed {
    Nothing,
    /// «Cancel» (or whatever the first button says: «Back», «Close», «Done»).
    Cancel,
    /// The action: clicked, or Enter in a field while it is enabled.
    Action,
}

/// Which row of buttons the footer is: decides the keyboard (see [`button_row`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Keys {
    Ordinary,
    /// A dialog that spends, opened by the person: [`button_row_spend`].
    Spend,
    /// An action that cannot be undone, or asked for by someone else:
    /// [`button_row_destructive`].
    Destructive,
}

/// «Cancel» on the left of the action, both right-aligned: a ghost button and a primary one.
///
/// ```ignore
/// let pressed = DialogFooter::new(tr!("Cancel"), tr!("Send the request"))
/// .busy(waiting, tr!("Sending…"))
/// .ready(ready)
/// .entered(entered)
/// .show(ui, a);
/// ```
///
/// - `ready`: whether the action can be pressed now. While `busy`, it cannot, whatever `ready`
///   says: the action is on its way and a second press would send it again.
/// - `entered`: Enter in a field of the dialog this frame. It presses the action when the action
///   is enabled, as a click would.
#[must_use = "a footer is drawn only by `show`"]
pub struct DialogFooter<'a> {
    cancel: &'a str,
    action: &'a str,
    busy: Option<&'a str>,
    ready: bool,
    cancel_enabled: bool,
    entered: bool,
    keys: Keys,
}

impl<'a> DialogFooter<'a> {
    /// «`cancel`» and «`action`»: an ordinary row, the action enabled.
    pub fn new(cancel: &'a str, action: &'a str) -> Self {
        Self {
            cancel,
            action,
            busy: None,
            ready: true,
            cancel_enabled: true,
            entered: false,
            keys: Keys::Ordinary,
        }
    }

    /// The row of a dialog that spends ([`button_row_spend`]).
    pub fn spend(mut self) -> Self {
        self.keys = Keys::Spend;
        self
    }

    /// The row of an action that cannot be undone ([`button_row_destructive`]).
    pub fn destructive(mut self) -> Self {
        self.keys = Keys::Destructive;
        self
    }

    /// Whether the action can be pressed.
    pub fn ready(mut self, ready: bool) -> Self {
        self.ready = ready;
        self
    }

    /// A proof already handed to the core cannot be cancelled by closing its dialog.
    pub fn cancel_enabled(mut self, enabled: bool) -> Self {
        self.cancel_enabled = enabled;
        self
    }

    /// While `busy`, the action reads `label` («Sending…») and cannot be pressed.
    pub fn busy(mut self, busy: bool, label: &'a str) -> Self {
        self.busy = busy.then_some(label);
        self
    }

    /// Enter in a field this frame: presses the action when it is enabled.
    pub fn entered(mut self, entered: bool) -> Self {
        self.entered = entered;
        self
    }

    /// Draws the footer; what was pressed.
    pub fn show(self, ui: &mut Ui, a: &mut Assets) -> Pressed {
        let row = |ui: &mut Ui| {
            // Both are drawn every frame, whatever is pressed: the row keeps its width.
            let cancel = button_enabled(
                ui,
                a,
                self.cancel,
                ButtonKind::Ghost,
                None,
                self.cancel_enabled,
            )
            .clicked();
            let enabled = self.ready && self.busy.is_none();
            let label = self.busy.unwrap_or(self.action);
            let clicked = primary_if(ui, a, label, enabled).clicked();
            if cancel {
                Pressed::Cancel
            } else if clicked || (self.entered && enabled) {
                Pressed::Action
            } else {
                Pressed::Nothing
            }
        };
        match self.keys {
            Keys::Ordinary => button_row(ui, row),
            Keys::Spend => button_row_spend(ui, row),
            Keys::Destructive => button_row_destructive(ui, row),
        }
    }
}

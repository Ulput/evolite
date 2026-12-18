//! R-6: the operator's BLS secret on the «Service» step, shown only after the wallet password.
//!
//! The secret and the clipboard live 60 seconds from the reveal (A6pass → A6b). Copying does
//! not extend that window. The secret is hidden and the clipboard wiped on the timer, «Hide
//! now», «Continue», «Back», closing the dialog and a wallet lock.

use evolite_api::CoreError;
use std::time::{Duration, Instant};
use zeroize::{Zeroize, Zeroizing};

/// How long the secret stays shown from the moment it was revealed.
pub(crate) const SHOWN_FOR: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(crate) enum Phase {
    /// A6: the secret is masked; «Show secret» is active.
    #[default]
    Hidden,
    /// A6pass: the wallet password is asked for.
    AskPassword,
    /// The reveal command was sent and its answer is awaited.
    Waiting,
    /// A6b: the full secret is on the screen with the countdown.
    Shown,
}

/// State of the BLS secret reveal on the «Service» step.
#[derive(Default)]
pub(crate) struct BlsReveal {
    phase: Phase,
    password: crate::secret::Secret<String>,
    refused: Option<CoreError>,
    /// Wiped when dropped or hidden.
    shown: Option<Zeroizing<String>>,
    revealed_at: Option<Instant>,
    copied: bool,
}

impl BlsReveal {
    pub(crate) fn phase(&self) -> Phase {
        self.phase
    }

    pub(crate) fn password(&mut self) -> &mut crate::secret::Secret<String> {
        &mut self.password
    }

    pub(crate) fn refused(&self) -> Option<&CoreError> {
        self.refused.as_ref()
    }

    pub(crate) fn waiting(&self) -> bool {
        self.phase == Phase::Waiting
    }

    /// The person changed the password field: the earlier refusal is no longer shown.
    pub(crate) fn password_changed(&mut self) {
        self.refused = None;
    }

    /// The secret is on screen and has not timed out yet.
    pub(crate) fn visible(&self) -> bool {
        self.shown.is_some() && self.phase == Phase::Shown
    }

    pub(crate) fn secret(&self) -> Option<&str> {
        self.shown.as_deref().map(String::as_str)
    }

    pub(crate) fn copied(&self) -> bool {
        self.copied
    }

    /// A6 → A6pass: the person pressed «Show secret».
    pub(crate) fn ask_password(&mut self) {
        if self.phase == Phase::Hidden {
            self.phase = Phase::AskPassword;
            self.password.zeroize();
            self.refused = None;
            self.copied = false;
        }
    }

    /// A6pass → back to A6: «Back» or closing the password prompt.
    pub(crate) fn back(&mut self) {
        if self.phase == Phase::AskPassword {
            self.phase = Phase::Hidden;
            self.password.zeroize();
            self.refused = None;
        }
    }

    /// «Hide now», the timer or leaving the step: drop the secret and clear the form.
    /// Returns whether a secret was on screen (the clipboard must be wiped now).
    pub(crate) fn hide(&mut self) -> bool {
        let was_shown = self.shown.take().is_some();
        self.phase = Phase::Hidden;
        self.password.zeroize();
        self.refused = None;
        self.revealed_at = None;
        self.copied = false;
        was_shown
    }

    /// Leaving the step or closing the dialog: the same cleanup as [`Self::hide`].
    pub(crate) fn leave(&mut self) -> bool {
        self.hide()
    }

    /// Whether the password may be sent: a non-empty password on the A6pass step.
    pub(crate) fn can_submit(&self) -> bool {
        self.phase == Phase::AskPassword && !self.password.is_empty()
    }

    /// Sends the reveal command once for the password typed.
    pub(crate) fn submit(&mut self) -> bool {
        if !self.can_submit() {
            return false;
        }
        self.phase = Phase::Waiting;
        self.refused = None;
        true
    }

    /// A wrong password keeps A6pass and clears the field; any other refusal is shown too.
    pub(crate) fn on_refused(&mut self, error: CoreError) {
        if self.phase != Phase::Waiting {
            return;
        }
        self.phase = Phase::AskPassword;
        self.password.zeroize();
        self.refused = Some(error);
    }

    /// The right password: A6b with the timer starting now. The password is wiped.
    pub(crate) fn on_revealed(&mut self, secret: Zeroizing<String>, now: Instant) {
        if self.phase != Phase::Waiting {
            return;
        }
        self.phase = Phase::Shown;
        self.password.zeroize();
        self.refused = None;
        self.shown = Some(secret);
        self.revealed_at = Some(now);
        self.copied = false;
    }

    /// The countdown label: time left until the secret hides, or zero once it has.
    pub(crate) fn left(&self, now: Instant) -> Duration {
        self.revealed_at.map_or(Duration::ZERO, |at| {
            SHOWN_FOR.saturating_sub(now.saturating_duration_since(at))
        })
    }

    /// Called on every frame: hides the secret at the end of the 60-second window.
    pub(crate) fn tick(&mut self, now: Instant) -> bool {
        if self.phase == Phase::Shown && self.left(now).is_zero() {
            return self.hide();
        }
        false
    }

    /// Copying does not extend the window: the reveal time stays as it was.
    pub(crate) fn copy(&mut self) -> Option<Zeroizing<String>> {
        if self.phase != Phase::Shown {
            return None;
        }
        self.copied = true;
        self.shown.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn revealed(now: Instant) -> BlsReveal {
        let mut r = BlsReveal::default();
        r.ask_password();
        *r.password() = crate::secret::Secret::new("pw".into());
        assert!(r.submit());
        assert!(r.waiting());
        r.on_revealed(Zeroizing::new("secret".into()), now);
        assert!(!r.waiting());
        r
    }

    /// R-6: the window is 60 seconds from the reveal, not from the last action.
    #[test]
    fn the_secret_lives_sixty_seconds_from_reveal() {
        let start = Instant::now();
        let mut r = revealed(start);
        assert_eq!(r.phase(), Phase::Shown);
        assert_eq!(r.secret(), Some("secret"));
        assert!(!r.tick(start + Duration::from_secs(59)));
        assert!(r.visible());
        assert_eq!(
            r.left(start + Duration::from_secs(59)),
            Duration::from_secs(1)
        );
        assert!(r.tick(start + SHOWN_FOR));
        assert!(!r.visible());
        assert_eq!(r.secret(), None, "the secret is dropped");
        assert_eq!(r.phase(), Phase::Hidden);
    }

    /// R-6: copying does not extend the window; it only changes the «Copied» label.
    #[test]
    fn copying_does_not_extend_the_window() {
        let start = Instant::now();
        let mut r = revealed(start);
        let late = start + Duration::from_secs(50);
        assert_eq!(r.copy().as_deref().map(String::as_str), Some("secret"));
        assert!(r.copied());
        assert_eq!(r.left(late), Duration::from_secs(10));
        assert!(r.tick(start + SHOWN_FOR), "still hides at 60 s from reveal");
        assert!(r.copy().is_none(), "nothing to copy once hidden");
    }

    /// Wrong password clears the field, keeps A6pass and says why; the right one shows the
    /// secret and wipes the password.
    #[test]
    fn a_wrong_password_clears_the_field_and_the_right_one_wipes_it() {
        let now = Instant::now();
        let mut r = BlsReveal::default();
        r.ask_password();
        *r.password() = crate::secret::Secret::new("wrong".into());
        assert!(r.submit());
        r.on_refused(CoreError::WrongPassword);
        assert_eq!(r.phase(), Phase::AskPassword);
        assert!(r.password().is_empty());
        assert_eq!(r.refused(), Some(&CoreError::WrongPassword));
        assert!(!r.submit(), "no command with an empty password");
        *r.password() = crate::secret::Secret::new("right".into());
        r.password_changed();
        assert_eq!(r.refused(), None);
        assert!(r.submit());
        r.on_revealed(Zeroizing::new("secret".into()), now);
        assert!(r.visible());
        assert!(r.password().is_empty());
        assert_eq!(r.refused(), None);
    }

    /// R-6: «Hide now», «Back», «Continue», closing and leaving clear the secret and report
    /// that the clipboard needs wiping.
    #[test]
    fn hiding_and_leaving_drop_the_secret_and_ask_to_wipe_the_clipboard() {
        let start = Instant::now();
        let mut r = revealed(start);
        let _ = r.copy();
        assert!(r.hide(), "the clipboard is wiped with the secret");
        assert_eq!(r.secret(), None);
        assert!(!r.copied());
        assert!(!r.hide(), "nothing more to wipe");

        let mut r = BlsReveal::default();
        r.ask_password();
        assert_eq!(r.phase(), Phase::AskPassword);
        r.back();
        assert_eq!(r.phase(), Phase::Hidden);

        let mut r = revealed(start);
        assert!(r.leave(), "closing the wizard wipes too");
        assert_eq!(r.phase(), Phase::Hidden);
    }
}

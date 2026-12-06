//! evolite's UI kit: what every screen draws with, and nothing about any one screen or the
//! wallet's core.
//!
//! - [`theme`]: the palette, fonts and type scale; [`icons`]: the SVG icons and the logo;
//! - [`i18n`]: the 15 interface languages (the catalogs are `evolite-ui/locales`); [`format`]:
//!   amounts, numbers and dates; [`words`]: plurals and a name shortened in its middle;
//! - [`rtl`]: the right-to-left mirror; [`a11y`] and [`focus`]: screen-reader names and the
//!   focus ring; [`clipboard`], [`secret_input`] and [`secret_words`]: what a secret needs;
//! - [`art`]: pictures the core draws, as textures; [`scroll`]: a scroll our code asks for;
//! - [`components`]: the hand-painted widgets (buttons, fields, cards, dialogs, notices, rows).
//!
//! The app (`evolite-ui`) re-exports these modules by the same names, so a screen writes
//! `crate::theme`, `crate::components` as before; the components that know the wallet stay there.

#![deny(unsafe_code)]

/// Marks interface text: the literal as it is, in English — the key the catalogs
/// (`locales/<code>.json`) translate and `extract.pl` collects from these marks. The words are
/// translated where they reach the screen ([`i18n::t`]), not here.
macro_rules! tr {
    ($text:literal) => {
        $text
    };
}

pub mod a11y;
pub mod art;
pub mod clipboard;
pub mod components;
pub mod focus;
pub mod format;
pub mod i18n;
pub mod icons;
pub mod rtl;
pub mod scroll;
pub mod secret_input;
pub mod secret_words;
pub mod theme;
pub mod words;

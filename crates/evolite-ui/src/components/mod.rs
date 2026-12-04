//! The components of the UI kit (`evolite-ui-kit`) and the ones that know the wallet: a payment's
//! flow and its password, the identities to choose from, credits after an operation, the QR
//! scanner, name suggestions, the network and a payment's status. Screens use both by one path.

pub use evolite_ui_kit::components::*;

mod credits_after;
mod identity_list;
mod identity_picker;
pub mod name_suggest;
mod qr;
mod secret_field;
pub mod secret_password;
pub mod spend_flow;
mod spend_password;
mod status;
mod tx_row;

pub use credits_after::*;
#[cfg(all(test, demo_core, feature = "dev-tools"))]
pub(crate) use identity_list::ASKED as LIST_ASKED;
pub use identity_list::{LIST_FROM, read_all_asked_id};
pub use identity_picker::*;
pub use qr::*;
pub use secret_field::*;
pub use spend_password::*;
pub use status::*;
pub use tx_row::*;

/// What the component files share; a glob import keeps their headers short.
mod prelude {
    pub(crate) use super::*;
    pub(crate) use evolite_ui_kit::components::prelude::*;
}

/// One muted line with an info icon: the screen shows an example, not the wallet (the demo).
#[cfg(demo_core)]
pub fn demo_line(ui: &mut egui::Ui, a: &mut Assets, text: &str) {
    let p = a.p;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        ui.add(a.icons.icon("info", p.muted, &p, 16.0));
        ui.label(muted_txt(&p, text, 13.0));
    });
}

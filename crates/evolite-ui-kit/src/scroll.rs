//! A scroll our code asks egui for, marked for this frame: the journal of a new screen tells it
//! from one the person made.

/// Where [`ask_scroll`] marks this frame.
fn asked_id() -> egui::Id {
    egui::Id::new("diag-scroll-asked")
}

/// BUG-71: our code is about to ask egui to scroll to something; the journal hears of it while a
/// screen is new.
pub fn ask_scroll(ctx: &egui::Context) {
    ctx.data_mut(|d| d.insert_temp(asked_id(), true));
}

/// Whether [`ask_scroll`] was called since the last time this was asked; the mark is taken.
pub fn take_asked(ctx: &egui::Context) -> bool {
    ctx.data_mut(|d| d.remove_temp::<bool>(asked_id()).unwrap_or(false))
}

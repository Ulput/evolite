//! Test-only access to the actual event router for deterministic delivery.

impl crate::app::App {
    pub(in crate::app) fn deliver_race_event(
        &mut self,
        ctx: &egui::Context,
        event: &evolite_api::Event,
    ) {
        self.hand_over(ctx, event);
    }
}

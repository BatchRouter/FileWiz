//! The buttons at the end of a dialog. The one that does it is on the right,
//! as in the questions of all Wiz apps.
use eframe::egui::{Align, Layout, Ui, vec2};
use wiz_ui::{CONTROL_HEIGHT, metrics};

fn row<T>(ui: &mut Ui, buttons: impl FnOnce(&mut Ui) -> T) -> T {
    ui.add_space(metrics::SPACE[2]);
    let size = vec2(ui.available_width(), CONTROL_HEIGHT);
    ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), buttons)
        .inner
}

/// Whether "Cancel" and whether the other button was pressed.
#[cfg(target_os = "linux")]
pub(super) fn answers(ui: &mut Ui, yes: &str, ready: bool) -> (bool, bool) {
    row(ui, |ui| {
        let yes = wiz_ui::Button::new(wiz_ui::Role::Primary, None, yes);
        let yes = ui.add_enabled(ready, yes).clicked();
        (ui.button("Cancel").clicked(), yes)
    })
}

pub(super) fn close(ui: &mut Ui) -> bool {
    row(ui, |ui| ui.button("Close").clicked())
}

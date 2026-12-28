use std::path::Path;

use eframe::egui::{self, Sense, Ui, pos2, vec2};
use wiz_ui::{
    Product, fonts,
    icons::{self, Icon},
};

use super::ui::{cell_text, paint_icon, path_label};
use super::{file_drag, is_trash};

const SEPARATOR: f32 = 10.0;
const MORE: f32 = 26.0;

/// Keep the current folder visible, with the closest parents that fit.
fn visible_count(widths: &[f32], available: f32) -> usize {
    let total = widths.iter().sum::<f32>() + SEPARATOR * widths.len().saturating_sub(1) as f32;
    if total <= available {
        return widths.len();
    }
    let mut remaining = available - MORE - SEPARATOR;
    let mut count = 0;
    for &width in widths {
        if count > 0 && width > remaining {
            break;
        }
        remaining -= width + SEPARATOR;
        count += 1;
    }
    count
}

/// Returns the chosen ancestor, or the current path to begin editing.
pub(super) fn breadcrumbs<'a>(ui: &mut Ui, width: f32, path: &'a Path) -> Option<&'a Path> {
    let palette = wiz_ui::theme::current(Product::FileWiz);
    let (bar, _) = ui.allocate_exact_size(vec2(width, wiz_ui::CONTROL_HEIGHT), Sense::hover());
    ui.painter().rect(
        bar,
        wiz_ui::metrics::CONTROL_CORNER,
        palette.bg,
        egui::Stroke::new(1.0_f32, palette.line),
        egui::StrokeKind::Inside,
    );
    let center = bar.center().y;
    let mut x = bar.left() + 4.0;
    let mut chosen = None;
    let mut parents = path.ancestors().collect::<Vec<_>>();
    if is_trash(path) {
        parents.truncate(1);
    }
    let font = fonts::font(ui.ctx(), 12.0, fonts::LABEL);
    let widths = parents
        .iter()
        .map(|p| {
            ui.painter()
                .layout_no_wrap(path_label(p).into_owned(), font.clone(), palette.text)
                .size()
                .x
                .ceil()
                + 14.0
        })
        .collect::<Vec<_>>();
    let room = bar.right() - x - 34.0;
    let shown = visible_count(&widths, room);
    let slot =
        |x, w| egui::Rect::from_min_size(pos2(x, bar.top() + 3.0), vec2(w, bar.height() - 6.0));
    if shown < parents.len() {
        let more = ui
            .interact(slot(x, MORE), ui.id().with("ancestors"), Sense::click())
            .on_hover_text("Show parent folders");
        if more.hovered() || more.has_focus() {
            ui.painter().rect_filled(more.rect, 5.0, palette.active);
        }
        paint_icon(ui, more.rect.center(), Icon::More, palette.text);
        egui::Popup::menu(&more).show(|ui| {
            ui.set_max_width(320.0);
            egui::ScrollArea::vertical()
                .max_height(280.0)
                .show(ui, |ui| {
                    for &parent in &parents[shown..] {
                        if ui
                            .add(egui::Button::new(path_label(parent).as_ref()).truncate())
                            .on_hover_text(parent.to_string_lossy())
                            .clicked()
                        {
                            chosen = Some(parent);
                            ui.close();
                        }
                    }
                });
        });
        x += MORE;
    }
    for i in (0..shown).rev() {
        if x > bar.left() + 4.0 {
            icons::paint(
                ui.painter(),
                egui::Rect::from_center_size(pos2(x + SEPARATOR / 2.0, center), vec2(11.0, 11.0)),
                Icon::ChevronRight,
                palette.muted,
                palette.muted,
            );
            x += SEPARATOR;
        }
        let folder = parents[i];
        let rect = slot(x, widths[i].min(bar.right() - x - 34.0));
        let response = ui
            .interact(rect, ui.id().with(("crumb", folder)), Sense::click())
            .on_hover_text(folder.to_string_lossy())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        if response.hovered() || response.has_focus() {
            ui.painter().rect_filled(rect, 5.0, palette.active);
        }
        let color = if i == 0 { palette.accent } else { palette.text };
        cell_text(ui, rect, &path_label(folder), 7.0, color, true);
        file_drag::target(ui, &response, folder);
        if response.clicked() {
            chosen = Some(folder);
        }
        x = rect.right();
    }
    let edit = ui
        .interact(
            slot(x, bar.right() - x - 3.0),
            ui.id().with("edit-path"),
            Sense::click(),
        )
        .on_hover_cursor(egui::CursorIcon::Text)
        .on_hover_text("Edit folder path (Ctrl+L or Alt+D)");
    paint_icon(
        ui,
        pos2(bar.right() - 16.0, center),
        Icon::Edit,
        if edit.hovered() {
            palette.accent
        } else {
            palette.muted
        },
    );
    if edit.clicked() {
        chosen = Some(path);
    }
    chosen
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overflow_preserves_the_nearest_parent_that_fits() {
        let widths = [50.0, 60.0, 100.0, 40.0];
        assert_eq!(visible_count(&widths, 280.0), 4);
        assert_eq!(visible_count(&widths, 156.0), 2);
        assert_eq!(visible_count(&widths, 155.0), 1);
        assert_eq!(visible_count(&[1200.0], 150.0), 1);
    }

    #[cfg(windows)]
    #[test]
    fn share_root_is_one_crumb() {
        let path = Path::new(r"\\nas\photos\2026\trip");
        let parts = path.ancestors().map(path_label).collect::<Vec<_>>();
        assert_eq!(parts, ["trip", "2026", r"\\nas\photos\"]);
    }
}

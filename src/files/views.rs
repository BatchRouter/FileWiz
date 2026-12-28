//! Layout state is serializable per folder. Decoded images and gestures live only in this window.
mod area;
mod artwork;

use super::model::{Column, Sort};
use super::ui::cell_text;
use eframe::egui::{self, Rect, Sense, Ui, pos2, vec2};
use serde::{Deserialize, Serialize};
use wiz_ui::{Product, fonts};

use area::Area;
use artwork::Pictures;

#[derive(Default)]
pub(super) struct Views {
    settings: Layout,
    pub pictures: Pictures,
    pub area: Area,
    stride: usize,
}

#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
struct Layout {
    grid: bool,
    tile: u16,
    order: [usize; 4],
    hidden: [bool; 4],
    widths: [f32; 4],
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            grid: false,
            tile: 116,
            order: [0, 1, 2, 3],
            hidden: [false; 4],
            widths: [0.0, 164.0, 119.0, 92.0],
        }
    }
}

impl Layout {
    fn checked(mut self) -> Self {
        let mut order = self.order;
        order.sort_unstable();
        if order != [0, 1, 2, 3]
            || self
                .widths
                .iter()
                .any(|w| !w.is_finite() || !(0.0..=1600.0).contains(w))
        {
            return Self::default();
        }
        self.tile = self.tile.clamp(78, 196);
        self.hidden[0] = false;
        self
    }
}

impl Views {
    pub fn layout(&self) -> serde_json::Value {
        serde_json::to_value(&self.settings).unwrap_or_default()
    }

    pub fn apply_layout(&mut self, value: &serde_json::Value) {
        self.settings = serde_json::from_value::<Layout>(value.clone())
            .unwrap_or_default()
            .checked();
    }

    pub fn stride(&self) -> usize {
        self.stride.max(1)
    }

    pub fn toggle_grid(&mut self) {
        self.settings.grid = !self.settings.grid;
    }

    pub fn grid(&self) -> bool {
        self.settings.grid
    }

    pub fn menu(&mut self, ui: &mut Ui) {
        let settings = &mut self.settings;
        ui.horizontal(|ui| {
            ui.selectable_value(&mut settings.grid, false, "Details");
            ui.selectable_value(&mut settings.grid, true, "Thumbnails");
        });
        if settings.grid {
            ui.add(egui::Slider::new(&mut settings.tile, 78..=196).text("Tile size"))
                .on_hover_text("Ctrl + mouse wheel over the grid");
        }
        ui.menu_button("Columns", |ui| column_menu(ui, settings));
        ui.separator();
    }

    pub fn geometry(&mut self, ui: &Ui, details_height: f32, tab: u64) -> Geometry {
        if self.grid() && ui.rect_contains_pointer(ui.available_rect_before_wrap()) {
            let zoom = ui.input(|input| input.zoom_delta());
            if zoom != 1.0 {
                self.settings.tile = (f32::from(self.settings.tile) * zoom)
                    .round()
                    .clamp(78.0, 196.0) as u16;
            }
        }
        let width = (ui.available_width() - 13.0).max(1.0);
        let tile = f32::from(self.settings.tile);
        self.stride = if self.grid() {
            (width / tile).floor().max(1.0) as usize
        } else {
            1
        };
        let stride = self.stride;
        Geometry {
            tab,
            stride,
            tile: self.grid(),
            height: if self.grid() {
                tile + 23.0
            } else {
                details_height
            },
            width: width / stride as f32,
            columns: self.settings.columns(width),
        }
    }

    pub fn header(
        &mut self,
        ui: &mut Ui,
        geo: &Geometry,
        sort: Sort,
        trash: bool,
    ) -> Option<Column> {
        let colors = wiz_ui::theme::current(Product::FileWiz);
        if geo.tile {
            let mut choice = None;
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new("Sort by")
                        .size(12.0)
                        .color(colors.muted),
                );
                ui.menu_button(title(sort.column, trash), |ui| {
                    for column in Column::ALL {
                        if ui
                            .selectable_label(sort.column == column, title(column, trash))
                            .clicked()
                        {
                            choice = Some(column);
                            ui.close();
                        }
                    }
                });
                let direction = if sort.ascending {
                    "Ascending"
                } else {
                    "Descending"
                };
                if ui.small_button(direction).clicked() {
                    choice = Some(sort.column);
                }
            });
            return choice;
        }

        let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), 31.0), Sense::hover());
        // The first striped file row uses surface. Give the headings a continuous
        // tinted band and a baseline that stays visible while rows scroll.
        let rule = colors.line.lerp_to_gamma(colors.muted, 0.38);
        ui.painter().rect_filled(
            bar,
            egui::CornerRadius {
                nw: 5,
                ne: 5,
                ..Default::default()
            },
            colors.hover,
        );
        ui.painter()
            .hline(bar.x_range(), bar.bottom() - 0.5, (1.0, rule));
        let mut choice = None;
        let mut previous = None;
        for &(column, start, end) in &geo.columns {
            let cell = Rect::from_x_y_ranges(bar.left() + start..=bar.left() + end, bar.y_range());
            let hit = ui.interact(
                cell.shrink2(vec2(4.0, 0.0)),
                ui.id().with(("sort", column as u8)),
                Sense::click(),
            );
            let active = column == sort.column;
            if active || hit.hovered() || hit.has_focus() {
                let fill = if hit.hovered() || hit.has_focus() {
                    colors.active.lerp_to_gamma(colors.accent, 0.10)
                } else {
                    colors.active
                };
                ui.painter()
                    .rect_filled(cell.shrink2(vec2(1.0, 2.0)), 4.0, fill);
            }
            if hit.clicked() {
                choice = Some(column);
            }
            hit.context_menu(|ui| contextwiz::menu(ui, |ui| column_menu(ui, &mut self.settings)));
            let label = title(column, trash);
            let mut text = cell;
            if active {
                ui.painter()
                    .hline(cell.x_range(), bar.bottom() - 1.0, (2.0, colors.accent));
                text.max.x -= 12.0;
                let width = ui
                    .painter()
                    .layout_no_wrap(
                        label.to_string(),
                        fonts::font(ui.ctx(), 12.0, fonts::LABEL),
                        colors.accent,
                    )
                    .size()
                    .x;
                let x = (cell.left() + width + 18.0).min(cell.right() - 10.0);
                let y = cell.center().y;
                let dy = if sort.ascending { 2.0 } else { -2.0 };
                ui.painter().line(
                    vec![
                        pos2(x - 3.5, y + dy),
                        pos2(x, y - dy),
                        pos2(x + 3.5, y + dy),
                    ],
                    (1.6, colors.accent),
                );
            }
            cell_text(
                ui,
                text,
                label,
                9.0,
                if active { colors.accent } else { colors.text },
                true,
            );
            if let Some((before, left)) = previous {
                let grip = Rect::from_center_size(cell.left_center(), vec2(8.0, bar.height()));
                let drag = ui
                    .interact(grip, ui.id().with(("divider", column as u8)), Sense::drag())
                    .on_hover_cursor(egui::CursorIcon::ResizeHorizontal)
                    .on_hover_text("Drag to resize. Right-click a title to change columns.");
                ui.painter().vline(
                    cell.left(),
                    cell.top() + 5.0..=cell.bottom() - 5.0,
                    (
                        1.0,
                        if drag.hovered() || drag.dragged() {
                            colors.accent
                        } else {
                            rule
                        },
                    ),
                );
                if drag.dragged()
                    && let Some(p) = drag.interact_pointer_pos()
                {
                    let min = left + minimum(before);
                    let max = end - minimum(column);
                    if max >= min {
                        let split = (p.x - bar.left()).clamp(min, max);
                        self.settings.widths[before as usize] = split - left;
                        self.settings.widths[column as usize] = end - split;
                    }
                }
            }
            previous = Some((column, start));
        }
        choice
    }
}

fn column_menu(ui: &mut Ui, settings: &mut Layout) {
    ui.set_width(218.0);
    for index in 0..4 {
        let id = settings.order[index];
        ui.horizontal(|ui| {
            let mut shown = !settings.hidden[id];
            if ui
                .add_enabled(
                    id != 0,
                    egui::Checkbox::new(&mut shown, Column::ALL[id].label()),
                )
                .changed()
            {
                settings.hidden[id] = !shown;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add_enabled(index < 3, egui::Button::new("→"))
                    .on_hover_text("Move right")
                    .clicked()
                {
                    settings.order.swap(index, index + 1);
                }
                if ui
                    .add_enabled(index > 0, egui::Button::new("←"))
                    .on_hover_text("Move left")
                    .clicked()
                {
                    settings.order.swap(index, index - 1);
                }
            });
        });
    }
    if ui.button("Reset columns").clicked() {
        *settings = Layout {
            grid: settings.grid,
            tile: settings.tile,
            ..Default::default()
        };
    }
}

fn title(column: Column, trash: bool) -> &'static str {
    match column {
        Column::Modified if trash => "Deleted",
        Column::Kind if trash => "Was in",
        _ => column.label(),
    }
}

fn minimum(column: Column) -> f32 {
    match column {
        Column::Name => 115.0,
        Column::Modified => 119.0,
        Column::Kind => 74.0,
        Column::Size => 74.0,
    }
}

impl Layout {
    fn columns(&self, width: f32) -> Vec<(Column, f32, f32)> {
        let mut shown = self
            .order
            .into_iter()
            .filter(|i| !self.hidden[*i])
            .map(|i| Column::ALL[i])
            .collect::<Vec<_>>();
        let mut minimum_total = shown.iter().copied().map(minimum).sum::<f32>();
        // Drop less useful fields only while this pane is too narrow.
        for column in [Column::Kind, Column::Modified, Column::Size] {
            if minimum_total > width && shown.contains(&column) {
                shown.retain(|c| *c != column);
                minimum_total -= minimum(column);
            }
        }
        let remaining = (width - minimum_total).max(0.0);
        let preferred = |c: Column| (self.widths[c as usize] - minimum(c)).max(0.0);
        let requested = shown.iter().copied().map(preferred).sum::<f32>();
        let mut x = 0.0;
        let mut cells = Vec::new();
        for column in shown {
            let end = if column == Column::Name {
                x + minimum(column)
                    + (remaining - requested).max(0.0)
                    + preferred(column) * (remaining / requested.max(1.0)).min(1.0)
            } else {
                x + minimum(column) + preferred(column) * (remaining / requested.max(1.0)).min(1.0)
            };
            cells.push((column, x, end.min(width)));
            x = end;
        }
        cells
    }
}

pub(super) struct Geometry {
    pub tab: u64,
    pub stride: usize,
    pub tile: bool,
    pub height: f32,
    pub width: f32,
    pub columns: Vec<(Column, f32, f32)>,
}

impl Geometry {
    pub fn cell(&self, origin: egui::Pos2, index: usize, pitch: f32) -> Rect {
        let x = origin.x + self.width * (index % self.stride) as f32;
        let y = origin.y + (index / self.stride) as f32 * pitch;
        let rect = Rect::from_min_size(pos2(x, y), vec2(self.width, self.height));
        if self.tile { rect.shrink(4.0) } else { rect }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn narrow_split_view_preserves_name_and_size() {
        let settings = Layout::default();
        let columns = settings.columns(275.0);
        assert!(columns[0].0 == Column::Name && columns[1].0 == Column::Size);
        assert_eq!(columns.last().unwrap().2, 275.0);
        assert_eq!(settings.columns(91.0).len(), 1);
    }
    #[test]
    fn layout_round_trip_keeps_widths_and_rejects_bad_keys() {
        let mut views = Views::default();
        views.apply_layout(&serde_json::json!({"order":[3,1,2,0], "grid":true,"tile":900,"hidden":[true,false,false,false]}));
        assert!(views.grid());
        assert_eq!(views.settings.tile, 196);
        let restored = views.layout();
        views.apply_layout(&serde_json::Value::Null);
        assert!(!views.grid());
        views.apply_layout(&restored);
        assert_eq!(views.settings.order, [3, 1, 2, 0]);
        assert!(!views.settings.hidden[0]);
        views.apply_layout(&serde_json::json!({"order":[7,7,0,1]}));
        assert_eq!(views.settings.order, [0, 1, 2, 3]);
    }
}

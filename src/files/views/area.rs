//! Capture selection only when the press began in the gaps or below the last row.
//! Keep its starting point in content coordinates so a drag can scroll past the viewport.
use eframe::egui::{self, Pos2, Rect, Ui, pos2};
use std::collections::HashSet;
use std::path::PathBuf;

use super::super::model::Row;
use super::Geometry;

struct Start {
    tab: u64,
    point: Pos2,
    previous: HashSet<PathBuf>,
}

#[derive(Default)]
pub(in crate::files) struct Area(Option<Start>);

impl Area {
    pub fn select(
        &mut self,
        ui: &Ui,
        viewport: Rect,
        geo: &Geometry,
        visible: &[&Row],
    ) -> Option<HashSet<PathBuf>> {
        let pitch = geo.height + ui.spacing().item_spacing.y;
        let scroll = ui.input(|input| input.pointer.interact_pos());
        let Some(end) = scroll else {
            self.0 = None;
            return None;
        };
        let start = self.0.as_ref().filter(|start| start.tab == geo.tab)?;
        let from = viewport.min + start.point.to_vec2();
        let marquee = Rect::from_two_pos(from, end);
        let painter = ui.painter().with_clip_rect(ui.clip_rect());
        let accent = ui.visuals().selection.stroke.color;
        painter.rect_filled(marquee, 2.0, accent.gamma_multiply(0.13));
        painter.rect_stroke(marquee, 2.0, (1.0, accent), egui::StrokeKind::Inside);
        let mut selected = start.previous.clone();
        let first = ((marquee.top() - viewport.top()).max(0.0) / pitch) as usize * geo.stride;
        let limit = ((((marquee.bottom() - viewport.top()).max(0.0) / pitch) as usize) + 1)
            .saturating_mul(geo.stride)
            .min(visible.len());
        for (index, row) in visible.iter().enumerate().take(limit).skip(first) {
            if marquee.intersects(geo.cell(viewport.min, index, pitch)) {
                selected.insert(row.entry.path.clone());
            }
        }
        if ui.input(|i| !i.pointer.primary_down()) {
            self.0 = None;
        } else {
            let clip = ui.clip_rect();
            let delta = if end.y < clip.top() + 10.0 {
                14.0
            } else if end.y > clip.bottom() - 10.0 {
                -14.0
            } else {
                0.0
            };
            if delta != 0.0 {
                ui.scroll_with_delta(egui::vec2(0.0, delta));
                ui.ctx().request_repaint();
            }
        }
        Some(selected)
    }

    pub fn start(
        &mut self,
        ui: &Ui,
        origin: Option<Pos2>,
        geo: &Geometry,
        top: Pos2,
        visible: usize,
        current: &HashSet<PathBuf>,
    ) {
        if ui.input(|i| i.key_pressed(egui::Key::Escape) || !i.focused) {
            self.0 = None;
            return;
        }
        let Some(p) = origin else { return };
        if !ui.clip_rect().contains(p) {
            return;
        }
        self.0 = None;
        if p.x >= top.x + geo.width * geo.stride as f32 + 5.0 {
            return;
        }
        let x = p.x - top.x;
        let y = p.y - top.y;
        if x < 0.0 || y < 0.0 {
            return;
        }
        let pitch = geo.height + ui.spacing().item_spacing.y;
        let index = (y / pitch) as usize * geo.stride + (x / geo.width) as usize;
        if index < visible && geo.cell(top, index, pitch).contains(p) {
            return;
        }
        let previous = if ui.input(|i| i.modifiers.ctrl || i.modifiers.shift) {
            current.clone()
        } else {
            HashSet::new()
        };
        self.0 = Some(Start {
            tab: geo.tab,
            point: pos2(x, y),
            previous,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::vec2;

    #[test]
    fn drag_from_a_grid_gap_can_select_adjacent_tiles_but_a_file_drag_cannot() {
        let ctx = egui::Context::default();
        let geometry = Geometry {
            tab: 2,
            stride: 3,
            width: 100.,
            height: 120.,
            tile: true,
            columns: vec![],
        };
        let _ = ctx.run_ui(Default::default(), |ui| {
            let at = ui.clip_rect().min + vec2(20., 20.);
            let mut area = Area::default();
            let paths = HashSet::from([PathBuf::from("first")]);
            area.start(ui, Some(at + vec2(20., 20.)), &geometry, at, 4, &paths);
            assert!(area.0.is_none());
            area.start(ui, Some(at + vec2(101., 20.)), &geometry, at, 4, &paths);
            assert!(area.0.is_some());
            area.start(ui, Some(at + vec2(204., 150.)), &geometry, at, 4, &paths);
            assert!(area.0.is_some());
        });
    }
}

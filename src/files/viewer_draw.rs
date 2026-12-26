//! Draws the viewer: the header, the picture, the row at the bottom and the
//! question for the Trash.
use eframe::egui::{
    self, Align2, Color32, Context, Key, Rect, RichText, Sense, Stroke, Ui, UiBuilder, Vec2,
    WidgetInfo, WidgetType, pos2, vec2,
};
use wiz_ui::{
    Button, Dialog, Header, Product,
    icons::Icon,
    motion::{self, Speed},
};

use super::TRASH;
use super::quick_load::{Class, Found, classify};
use super::viewer::{Command, Viewer};
use super::viewer_math::{ZOOM_STEP, around, corners, held, scales, title, turned};

/// How long the row stays after the mouse rests.
const ROW_STAYS: f64 = 2.0;
/// One notch of a wheel pans this much of its distance.
const WHEEL: f32 = 1.0;

fn colors(ctx: &Context) -> wiz_ui::Palette {
    wiz_ui::palette(ctx)
}

/// Where the picture was drawn last, to zoom around a point.
#[derive(Clone, Copy)]
struct Shown {
    area: Rect,
    own: Vec2,
    scale: f32,
}

fn shown_id() -> egui::Id {
    egui::Id::new("filewiz-viewer-shown")
}

impl Viewer {
    /// Zooms so that the point at `at`, or the middle, stays where it is.
    pub(super) fn zoom_by(&mut self, ctx: &Context, factor: f32, at: Option<egui::Pos2>) {
        let Some(shown) = ctx.data(|data| data.get_temp::<Shown>(shown_id())) else {
            return;
        };
        let scales = scales(shown.own, shown.area.size(), ctx.pixels_per_point());
        let now = self.zoom.unwrap_or(scales.fit);
        let next = scales.zoomed(now, factor);
        let at = at.map_or(Vec2::ZERO, |at| at - shown.area.center());
        self.pan = next.map_or(Vec2::ZERO, |next| around(self.pan, at, now, next));
        self.zoom = next;
        // Kept, so that a second step before the next frame counts from here.
        let scale = next.unwrap_or(scales.fit);
        ctx.data_mut(|data| data.insert_temp(shown_id(), Shown { scale, ..shown }));
    }

    pub(super) fn real_size(&mut self, ctx: &Context, at: Option<egui::Pos2>) {
        let Some(shown) = ctx.data(|data| data.get_temp::<Shown>(shown_id())) else {
            return;
        };
        self.zoom_by(ctx, 1.0 / ctx.pixels_per_point() / shown.scale, at);
    }

    pub(super) fn draw(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let palette = colors(&ctx);
        if !self.full {
            let name = title(self.path());
            Header::new(Product::FileWiz)
                .title(&name)
                .window()
                .show_inside(ui, |_| {});
        }
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(palette.bg))
            .show_inside(ui, |ui| self.stage(ui));
        self.row(&ctx);
        self.question(&ctx);
    }

    fn stage(&mut self, ui: &mut Ui) {
        let area = ui.available_rect_before_wrap();
        // The edges of the window stay free for resizing.
        let inner = if self.full { area } else { area.shrink(6.0) };
        ui.set_clip_rect(area);
        if self.empty {
            return notice(ui, inner, "There are no more pictures or PDF files here.");
        }
        if self.gone {
            return notice(ui, inner, "This file was deleted or moved.");
        }
        let pdf = classify(self.path(), false) == Class::Pdf;
        let problem = match self.found() {
            None => return waiting(ui, inner),
            Some(Found::Picture(image, [width, height])) => {
                let own = vec2(*width as f32, *height as f32);
                let image = image.id();
                return self.picture(ui, inner, image, own);
            }
            Some(Found::Page(image, _)) => {
                let (image, own) = (image.id(), image.size_vec2());
                return self.picture(ui, inner, image, own);
            }
            Some(Found::Problem(message)) => *message,
            Some(_) if pdf => "A PDF cannot be shown here.",
            Some(_) => "This kind of file cannot be shown here.",
        };
        notice(ui, inner, problem);
        let below = Rect::from_min_size(
            pos2(inner.left(), inner.center().y + 16.0),
            vec2(inner.width(), 40.0),
        );
        ui.scope_builder(UiBuilder::new().max_rect(below), |ui| {
            ui.vertical_centered(|ui| {
                if ui
                    .add(Button::secondary(Icon::Open, "Open in its app"))
                    .clicked()
                {
                    let ctx = ui.ctx().clone();
                    self.run(&ctx, Command::Open);
                }
            });
        });
    }

    fn picture(&mut self, ui: &mut Ui, area: Rect, image: egui::TextureId, stored: Vec2) {
        let ctx = ui.ctx().clone();
        let own = turned(stored, self.turns);
        let response = ui.interact(area, ui.id().with("picture"), Sense::click_and_drag());
        let name = title(self.path());
        response.widget_info(|| WidgetInfo::labeled(WidgetType::Image, true, &name));
        let scales = scales(own, area.size(), ctx.pixels_per_point());
        let scale = self.zoom.unwrap_or(scales.fit);
        ctx.data_mut(|data| {
            data.insert_temp(shown_id(), Shown { area, own, scale });
        });
        let pointer = response.hover_pos();
        if response.double_clicked() {
            if self.zoom.is_some() {
                self.run(&ctx, Command::Fit);
            } else {
                self.real_size(&ctx, pointer);
                ctx.request_repaint();
            }
        }
        if response.hovered() {
            let (zoom, scroll) = ui.input(|input| (input.zoom_delta(), input.smooth_scroll_delta));
            if zoom != 1.0 {
                self.zoom_by(&ctx, zoom, pointer);
            } else if scroll != Vec2::ZERO {
                self.pan += scroll * WHEEL;
            }
        }
        let dragged = response.dragged();
        if dragged {
            self.pan += response.drag_delta();
        }
        let scale = self.zoom.unwrap_or(scales.fit);
        let size = own * scale;
        self.pan = held(self.pan, size, area.size());
        let target = Rect::from_center_size(area.center() + self.pan, size);
        // A dragged picture stays with the pointer. A new file or a turned one
        // is in its place at once.
        let rect = if dragged {
            target
        } else {
            let key = ("filewiz-viewer", self.path(), self.page, self.turns);
            motion::rect(&ctx, key, target, Speed::Panel)
        };
        if size.x > area.width() + 0.5 || size.y > area.height() + 0.5 {
            response.on_hover_and_drag_cursor(egui::CursorIcon::Grab);
        }
        let mut mesh = egui::Mesh::with_texture(image);
        let places = [
            rect.left_top(),
            rect.right_top(),
            rect.right_bottom(),
            rect.left_bottom(),
        ];
        for (pos, uv) in places.into_iter().zip(corners(self.turns)) {
            mesh.vertices.push(egui::epaint::Vertex {
                pos,
                uv,
                color: Color32::WHITE,
            });
        }
        mesh.indices = vec![0, 1, 2, 0, 2, 3];
        ui.painter().add(mesh);
    }

    fn row(&mut self, ctx: &Context) {
        let now = ctx.input(|input| input.time);
        let moved =
            ctx.input(|input| input.pointer.delta() != Vec2::ZERO || input.pointer.any_pressed());
        if moved {
            self.last_move = now;
        }
        let focused = ctx.memory(|memory| memory.focused().is_some());
        let over = ctx.data(|data| data.get_temp::<Rect>(egui::Id::new("filewiz-viewer-row")));
        let over = over
            .zip(ctx.input(|input| input.pointer.hover_pos()))
            .is_some_and(|(row, pointer)| row.contains(pointer));
        let left = self.last_move + ROW_STAYS - now;
        let wanted = left > 0.0 || focused || over;
        if left > 0.0 {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(left));
        }
        let shown = motion::shown(ctx, "filewiz-viewer-row", wanted, Speed::Panel);
        self.page_number(ctx, shown);
        self.message(ctx, now);
        if shown <= 0.0 {
            ctx.data_mut(|data| data.remove::<Rect>(egui::Id::new("filewiz-viewer-row")));
            return;
        }
        let palette = colors(ctx);
        let area = egui::Area::new(egui::Id::new("filewiz-viewer-row-area"))
            .anchor(Align2::CENTER_BOTTOM, vec2(0.0, -16.0))
            .show(ctx, |ui| {
                ui.set_opacity(shown);
                egui::Frame::new()
                    .fill(palette.panel)
                    .stroke(Stroke::new(1.0_f32, palette.line))
                    .corner_radius(10)
                    .inner_margin(6)
                    .show(ui, |ui| ui.horizontal(|ui| self.buttons(ui)));
            });
        ctx.data_mut(|data| {
            data.insert_temp(egui::Id::new("filewiz-viewer-row"), area.response.rect);
        });
    }

    fn buttons(&mut self, ui: &mut Ui) {
        let mut ask = None;
        let mut button = |ui: &mut Ui, icon, label: &str, command| {
            if ui.add(Button::icon(icon, label)).clicked() {
                ask = Some(command);
            }
        };
        button(ui, Icon::Back, "Back (Left)", Command::Step(-1));
        button(ui, Icon::Forward, "Forward (Right)", Command::Step(1));
        wiz_ui::header::divider(ui);
        if classify(self.path(), false) == Class::Pdf {
            button(ui, Icon::Up, "Page before (Page Up)", Command::Page(-1));
            let text = page_text(self.page, self.pages);
            ui.label(RichText::new(text).color(colors(ui.ctx()).text));
            button(
                ui,
                Icon::ChevronDown,
                "Page after (Page Down)",
                Command::Page(1),
            );
            wiz_ui::header::divider(ui);
        }
        let smaller = drawn(ui, "Zoom out (-)", |painter, rect, pen| {
            painter.hline(rect.x_range(), rect.center().y, pen);
        });
        if smaller {
            ask = Some(Command::Zoom(1.0 / ZOOM_STEP));
        }
        let mut button = |ui: &mut Ui, icon, label: &str, command| {
            if ui.add(Button::icon(icon, label)).clicked() {
                ask = Some(command);
            }
        };
        button(ui, Icon::Plus, "Zoom in (+)", Command::Zoom(ZOOM_STEP));
        button(ui, Icon::Refresh, "Turn (R)", Command::Turn(1));
        let label = if self.full {
            "Leave full screen (F11)"
        } else {
            "Full screen (F11)"
        };
        if drawn(ui, label, four_corners) {
            ask = Some(Command::Full);
        }
        wiz_ui::header::divider(ui);
        let mut button = |ui: &mut Ui, icon, label: &str, command| {
            if ui.add(Button::icon(icon, label)).clicked() {
                ask = Some(command);
            }
        };
        button(ui, Icon::Folder, "Show in folder (Ctrl+E)", Command::Folder);
        let label = format!("Move to {TRASH} (Delete)");
        button(ui, Icon::Trash, &label, Command::Trash);
        if let Some(command) = ask {
            let ctx = ui.ctx().clone();
            self.run(&ctx, command);
        }
    }

    /// Which page of how many, also while the row is away.
    fn page_number(&self, ctx: &Context, row: f32) {
        let paged = matches!(self.found(), Some(Found::Page(..)));
        if paged && !self.gone && !self.empty && (!self.full || row > 0.0) {
            let top = if self.full {
                12.0
            } else {
                wiz_ui::header::HEIGHT + 12.0
            };
            let at = (Align2::RIGHT_TOP, vec2(-12.0, top));
            pill(
                ctx,
                "filewiz-viewer-page",
                at,
                &page_text(self.page, self.pages),
            );
        }
    }

    fn message(&mut self, ctx: &Context, now: f64) {
        let Some((message, until)) = &self.said else {
            return;
        };
        if now >= *until {
            self.said = None;
            return;
        }
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(until - now));
        let at = (Align2::CENTER_BOTTOM, vec2(0.0, -76.0));
        pill(ctx, "filewiz-viewer-said", at, message);
    }

    fn question(&mut self, ctx: &Context) {
        if !self.asking {
            return;
        }
        let question = format!("Move to {TRASH}?");
        let text = format!("“{}” is moved to the {TRASH}.", title(self.path()));
        let yes = format!("Move to {TRASH}");
        let answer = Dialog::new(&question, &text)
            .yes(&yes)
            .no("Cancel")
            .danger()
            .show(ctx);
        if let Some(yes) = answer {
            self.asking = false;
            ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, Key::Escape));
            if yes && !self.gone {
                self.trash(ctx);
            }
            ctx.request_repaint();
        }
    }
}

fn page_text(page: u32, pages: Option<u32>) -> String {
    match pages {
        Some(pages) => format!("{page} of {pages}"),
        None => format!("Page {page}"),
    }
}

fn pill(ctx: &Context, id: &str, (anchor, offset): (Align2, Vec2), text: &str) {
    let palette = colors(ctx);
    egui::Area::new(egui::Id::new(id))
        .anchor(anchor, offset)
        .interactable(false)
        .show(ctx, |ui| {
            egui::Frame::new()
                .fill(palette.panel)
                .stroke(Stroke::new(1.0_f32, palette.line))
                .corner_radius(8)
                .inner_margin(egui::Margin::symmetric(12, 6))
                .show(ui, |ui| {
                    ui.add(egui::Label::new(RichText::new(text).color(palette.text)).extend());
                });
        });
}

/// A square button with a mark that the shared icons do not have.
fn drawn(ui: &mut Ui, label: &str, mark: impl FnOnce(&egui::Painter, Rect, Stroke)) -> bool {
    let palette = colors(ui.ctx());
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(32.0), Sense::click());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, label));
    let near = response.hovered() || response.has_focus();
    if near {
        ui.painter().rect_filled(rect, 8.0, palette.hover);
    }
    if response.has_focus() {
        let ring = Stroke::new(2.0_f32, palette.accent);
        ui.painter()
            .rect_stroke(rect, 8.0, ring, egui::StrokeKind::Inside);
    }
    let color = if near { palette.text } else { palette.muted };
    let icon = Rect::from_center_size(rect.center(), Vec2::splat(14.0));
    mark(ui.painter(), icon, Stroke::new(1.6_f32, color));
    wiz_ui::tooltip(response, label).clicked()
}

fn four_corners(painter: &egui::Painter, rect: Rect, pen: Stroke) {
    for (corner, x, y) in [
        (rect.left_top(), 5.0, 5.0),
        (rect.right_top(), -5.0, 5.0),
        (rect.left_bottom(), 5.0, -5.0),
        (rect.right_bottom(), -5.0, -5.0),
    ] {
        painter.line(
            vec![corner + vec2(0.0, y), corner, corner + vec2(x, 0.0)],
            pen,
        );
    }
}

fn notice(ui: &mut Ui, area: Rect, message: &str) {
    let palette = colors(ui.ctx());
    let galley = ui.painter().layout(
        message.to_owned(),
        egui::FontId::proportional(15.0),
        palette.muted,
        (area.width() - 32.0).max(80.0),
    );
    let at = area.center() - vec2(galley.size().x / 2.0, galley.size().y);
    ui.painter().galley(at, galley, palette.muted);
    let line = Rect::from_center_size(area.center(), vec2(area.width(), 30.0));
    ui.interact(line, ui.id().with("notice"), Sense::hover())
        .widget_info(|| WidgetInfo::labeled(WidgetType::Label, true, message));
}

fn waiting(ui: &mut Ui, area: Rect) {
    if motion::on(ui.ctx()) {
        egui::Spinner::new()
            .size(24.0)
            .paint_at(ui, Rect::from_center_size(area.center(), Vec2::splat(24.0)));
    } else {
        notice(ui, area, "Loading…");
    }
}

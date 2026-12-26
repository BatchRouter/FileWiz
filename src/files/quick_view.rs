//! Draws quick look over the middle of the window.
use eframe::egui::{
    self, Align, Context, Layout, Rect, RichText, Sense, Stroke, TextureHandle, Ui, UiBuilder, vec2,
};
use wiz_ui::{
    Button, Product, fonts,
    icons::{self, Icon},
    motion::{self, Speed},
};

use super::Browser;
use super::model::byte_size;
use super::quick::class_of;
use super::quick_load::{Class, Found};
use super::ui::file_icon;

fn colors() -> wiz_ui::Palette {
    wiz_ui::theme::current(Product::FileWiz)
}

/// What is said about the shown item.
struct Facts {
    name: String,
    line: String,
    class: Class,
    icon: Icon,
}

#[derive(Clone, Copy)]
enum Ask {
    Close,
    Play,
}

impl Browser {
    pub(super) fn quick_layer(&mut self, ctx: &Context) {
        if self.quick_is_open() && (self.dialog_open() || self.settings_open) {
            self.quick_close();
        }
        // Asked in every frame, so that it grows from nothing when it opens.
        let shown = motion::shown(ctx, "filewiz-quick", self.quick_is_open(), Speed::Large);
        if self.quick.is_none() {
            return;
        }
        match self.quick_wishes() {
            Some((current, beside)) => {
                if let Some(quick) = &mut self.quick {
                    quick.read(ctx, current, beside);
                }
            }
            None => self.quick_close(),
        }
        let Some(facts) = self.quick_facts().filter(|_| shown > 0.0) else {
            if !self.quick_is_open() {
                self.quick = None;
            }
            return;
        };
        let screen = ctx.content_rect();
        let size = vec2((screen.width() - 80.0).min(960.0), screen.height() - 64.0);
        let full = Rect::from_center_size(screen.center(), size);
        // It grows out of its row, or out of the middle when that is not seen.
        let from = self
            .row_at
            .unwrap_or_else(|| Rect::from_center_size(full.center(), size * 0.9));
        let rect = from.lerp_towards(&full, shown);
        let id = egui::Id::new("filewiz-quick-look");
        let area = egui::Area::new(id)
            .kind(egui::UiKind::Modal)
            .order(egui::Order::Foreground)
            .sense(Sense::hover())
            .constrain(false)
            .fixed_pos(rect.min);
        let modal = egui::Modal::new(id)
            .area(area)
            .frame(egui::Frame::NONE)
            .backdrop_color(colors().bg.gamma_multiply(0.75 * shown))
            .show(ctx, |ui| {
                ui.set_opacity(shown);
                let (rect, _) = ui.allocate_exact_size(rect.size(), Sense::hover());
                ui.painter().rect(
                    rect,
                    10.0,
                    colors().panel,
                    Stroke::new(1.0_f32, colors().line),
                    egui::StrokeKind::Inside,
                );
                let inner = UiBuilder::new()
                    .max_rect(rect.shrink(14.0))
                    .layout(Layout::bottom_up(Align::Center));
                ui.scope_builder(inner, |ui| {
                    ui.set_clip_rect(rect.intersect(ui.clip_rect()));
                    self.quick_contents(ui, &facts)
                })
                .inner
            });
        let ask = modal
            .inner
            .or_else(|| modal.backdrop_response.clicked().then_some(Ask::Close));
        match ask.filter(|_| self.quick_is_open()) {
            Some(Ask::Close) => self.quick_close(),
            Some(Ask::Play) => self.quick_activate(),
            None => {}
        }
    }

    fn quick_facts(&self) -> Option<Facts> {
        let (row, place) = self.quick_row()?;
        let path = &row.entry.path;
        let class = class_of(path, row.entry.kind);
        let trash = super::is_trash(&self.tab().path);
        let mut parts = Vec::new();
        if let Some((now, count)) = place {
            parts.push(format!("{now} of {count}"));
        }
        if trash {
            parts.push(format!("Was in {}", row.file_type));
        } else {
            parts.push(row.file_type.clone());
        }
        let quick = self.quick.as_ref()?;
        if let Some(Found::Picture(_, [width, height])) = quick.found() {
            parts.push(format!("{width} × {height}"));
        }
        if class != Class::Folder {
            parts.push(byte_size(row.bytes));
        }
        if trash {
            parts.push(format!("Deleted {}", row.modified_label));
        } else {
            parts.push(row.modified_label.clone());
        }
        if class == Class::Pdf && matches!(quick.found(), Some(Found::Page(..))) {
            parts.push(format!("Page {}", quick.page));
        }
        Some(Facts {
            name: row.entry.label.clone(),
            line: parts.join("   ·   "),
            class,
            icon: if class == Class::Folder {
                Icon::Folder
            } else {
                file_icon(path)
            },
        })
    }

    /// Lays out from the bottom: the facts, the name and then what is left.
    fn quick_contents(&mut self, ui: &mut Ui, facts: &Facts) -> Option<Ask> {
        let mut ask = None;
        let muted = colors().muted;
        ui.add(egui::Label::new(RichText::new(&facts.line).size(12.0).color(muted)).truncate());
        ui.add(egui::Label::new(fonts::heading(ui.ctx(), &facts.name).size(17.0)).truncate());
        if matches!(facts.class, Class::Video | Class::Sound) {
            ui.add_space(4.0);
            if ui.add(Button::secondary(Icon::Play, "Play")).clicked() {
                ask = Some(Ask::Play);
            }
        }
        ui.add_space(8.0);
        let mut body = ui.available_rect_before_wrap();
        let top = Rect::from_min_size(body.min, vec2(body.width(), 30.0));
        ui.scope_builder(
            UiBuilder::new()
                .max_rect(top)
                .layout(Layout::right_to_left(Align::Center)),
            |ui| {
                if ui
                    .add(Button::icon(Icon::Close, "Close (Space or Esc)"))
                    .clicked()
                {
                    ask = Some(Ask::Close);
                }
            },
        );
        body.min.y += 36.0;
        let scroll = self
            .quick
            .as_mut()
            .map_or(0, |quick| std::mem::take(&mut quick.scroll));
        let Some(quick) = &self.quick else { return ask };
        ui.scope_builder(
            UiBuilder::new()
                .max_rect(body)
                .layout(Layout::top_down(Align::Center)),
            |ui| show_found(ui, facts, quick.found(), (&quick.at, scroll)),
        );
        ask
    }
}

fn show_found(
    ui: &mut Ui,
    facts: &Facts,
    found: Option<&Found<TextureHandle>>,
    (path, scroll): (&std::path::Path, isize),
) {
    let area = ui.available_size();
    match found {
        None => {
            ui.add_space((area.y / 2.0 - 16.0).max(0.0));
            if motion::on(ui.ctx()) {
                ui.add(egui::Spinner::new().size(24.0));
            } else {
                ui.label(RichText::new("Loading…").color(colors().muted));
            }
        }
        Some(Found::Picture(image, [width, height])) => {
            picture(ui, image, vec2(*width as f32, *height as f32));
        }
        Some(Found::Page(image, _) | Found::Frame(image)) => picture(ui, image, image.size_vec2()),
        Some(Found::Text { text, truncated }) => {
            if *truncated {
                ui.label(
                    RichText::new("Showing the first 32 KiB.")
                        .size(11.0)
                        .color(colors().muted),
                );
            }
            if text.is_empty() {
                notice(ui, facts.icon, "This file is empty.");
            } else {
                text_view(ui, path, text, scroll);
            }
        }
        Some(Found::Folder { count, more }) => {
            let items = match (count, more) {
                (count, true) => format!("More than {count} items"),
                (1, false) => "1 item".to_owned(),
                (count, false) => format!("{count} items"),
            };
            notice(ui, facts.icon, &items);
        }
        Some(Found::Sound(Some(seconds))) => {
            let length = format!("{}:{:02}", seconds / 60, seconds % 60);
            notice(ui, facts.icon, &length);
        }
        Some(Found::Problem(message)) => notice(ui, facts.icon, message),
        Some(Found::Sound(None) | Found::Nothing | Found::PastEnd) => notice(ui, facts.icon, ""),
    }
}

/// As large as fits, and never larger than it is.
fn fitted(own: egui::Vec2, room: egui::Vec2) -> egui::Vec2 {
    let scale = (room.x / own.x).min(room.y / own.y).min(1.0);
    own * scale.max(0.0)
}

fn picture(ui: &mut Ui, image: &TextureHandle, own: egui::Vec2) {
    let room = ui.available_rect_before_wrap();
    let rect = Rect::from_center_size(room.center(), fitted(own, room.size()));
    egui::Image::from_texture(image).paint_at(ui, rect);
}

fn text_view(ui: &mut Ui, path: &std::path::Path, text: &str, scroll: isize) {
    egui::Frame::new()
        .fill(colors().bg)
        .corner_radius(8.0)
        .inner_margin(12)
        .show(ui, |ui| {
            egui::ScrollArea::vertical()
                .id_salt(("filewiz-quick-text", path))
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    if scroll != 0 {
                        let height = ui.clip_rect().height() * 0.9;
                        ui.scroll_with_delta(vec2(0.0, -(scroll as f32) * height));
                    }
                    ui.with_layout(Layout::top_down(Align::Min), |ui| {
                        let text = RichText::new(text)
                            .monospace()
                            .size(13.0)
                            .color(colors().text);
                        ui.add(egui::Label::new(text).wrap().selectable(true));
                    });
                });
        });
}

fn notice(ui: &mut Ui, icon: Icon, message: &str) {
    ui.add_space((ui.available_height() / 2.0 - 70.0).max(0.0));
    let (rect, _) = ui.allocate_exact_size(vec2(96.0, 96.0), Sense::hover());
    icons::paint(ui.painter(), rect, icon, colors().accent, colors().accent);
    ui.add_space(12.0);
    ui.add(egui::Label::new(RichText::new(message).size(14.0).color(colors().muted)).wrap());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_fits_and_is_never_made_larger() {
        let room = vec2(800.0, 600.0);
        assert_eq!(fitted(vec2(100.0, 50.0), room), vec2(100.0, 50.0));
        assert_eq!(fitted(vec2(1600.0, 600.0), room), vec2(800.0, 300.0));
        assert_eq!(fitted(vec2(600.0, 2400.0), room), vec2(150.0, 600.0));
        assert_eq!(fitted(vec2(10.0, 10.0), vec2(-4.0, 5.0)), vec2(0.0, 0.0));
    }
}

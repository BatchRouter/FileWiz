//! Keyboard actions and local tags share the same selection as the file list.
mod palette;
mod tags;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use eframe::egui::{self, Color32, Context, Ui};
use tags::{Hue, Tag, Tags};
use wiz_ui::{Button, fonts, icons::Icon};

use super::{Browser, is_trash, model::Tab};

pub(super) struct Commands {
    panel: Option<Panel>,
    tags: Tags,
}

enum Panel {
    Palette(palette::Palette),
    Tag {
        items: Vec<PathBuf>,
        tag: Tag,
        focus: bool,
        error: Option<String>,
    },
    Filter,
}

impl Commands {
    pub(super) fn new(verify: bool) -> Self {
        Self {
            panel: None,
            tags: Tags::load(verify),
        }
    }

    pub(super) fn open(&self) -> bool {
        self.panel.is_some()
    }

    pub(super) fn tag_color(&self, path: &Path) -> Option<Color32> {
        self.tags.get(path).map(|tag| tag.hue.color())
    }

    pub(super) fn tag_label(&self, path: &Path) -> Option<&str> {
        self.tags.get(path).map(|tag| tag.label.as_str())
    }

    pub(super) fn renamed(&mut self, changed: &[(PathBuf, PathBuf)]) -> Result<(), String> {
        self.tags.rename(changed)
    }

    pub(super) fn tag_rows(&self, tab: &mut Tab) {
        self.tags.tag_rows(tab);
    }

    pub(super) fn update_tags(&mut self, tabs: &mut [Tab]) {
        self.tags.update(tabs);
    }
}

/// The filter and search names have already been lowercased by the listing.
/// '#red' means an exact tag and '#red photo' also checks the filename.
/// '##' escapes a literal leading hash in a filename.
pub(super) fn matches_filter(name: &str, tag: Option<&str>, query: &str) -> bool {
    let Some(rest) = query.strip_prefix('#') else {
        return name.contains(query);
    };
    if rest.starts_with('#') {
        return name.contains(rest);
    }
    let Some(tag) = tag else { return false };
    let (key, filename) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
    (key.is_empty() || key == tag) && name.contains(filename.trim_start())
}

impl Browser {
    pub(super) fn command_palette(&mut self) {
        if !self.choosing() {
            self.commands.panel = Some(Panel::Palette(palette::Palette::default()));
        }
    }

    fn can_tag(&self) -> bool {
        self.available()
            && !self.choosing()
            && self.inside().is_none()
            && !is_trash(&self.tab().path)
    }

    pub(super) fn tag_selection(&mut self) {
        if !self.can_tag() || self.tab().selection.is_empty() {
            self.status = Some((
                "Select files or folders in a regular folder to tag them.".into(),
                true,
            ));
            return;
        }
        if let Err(message) = self.commands.tags.reload() {
            self.status = Some((message, true));
            return;
        }
        let items: Vec<_> = self.tab().selection.iter().cloned().collect();
        let same = self.commands.tags.get(&items[0]).filter(|first| {
            items
                .iter()
                .all(|item| self.commands.tags.get(item) == Some(*first))
        });
        self.commands.panel = Some(Panel::Tag {
            items,
            tag: same.cloned().unwrap_or_else(|| Tag {
                label: String::new(),
                hue: Hue::default(),
            }),
            focus: true,
            error: None,
        });
    }

    pub(super) fn filter_tags(&mut self) {
        if let Err(message) = self.commands.tags.reload() {
            self.status = Some((message, true));
            return;
        }
        self.commands.panel = Some(Panel::Filter);
    }

    fn filter_by(&mut self, query: String) {
        let tab = self.tab_mut();
        tab.filter = query;
        tab.clear_selection();
        tab.reveal = Some(0);
    }

    pub(super) fn commands_ui(&mut self, ctx: &Context) {
        let Some(mut panel) = self.commands.panel.take() else {
            return;
        };
        let response = egui::Modal::new(egui::Id::new("filewiz-commands")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 52.0).clamp(240.0, 462.0));
            match &mut panel {
                Panel::Palette(palette) => {
                    if let Some(command) = palette.show(ui, self) {
                        command.run(self, ctx);
                        return true;
                    }
                }
                Panel::Tag {
                    items,
                    tag,
                    focus,
                    error,
                } => {
                    if let Some(choice) = tag_editor(
                        ui,
                        &self.commands.tags,
                        items,
                        tag,
                        std::mem::take(focus),
                        error.as_deref(),
                    ) {
                        let selected = match choice {
                            Edit::Cancel => return true,
                            Edit::Clear => None,
                            Edit::Apply => {
                                tag.label = tag.label.trim().to_owned();
                                Some(tag.clone())
                            }
                        };
                        match self.commands.tags.assign(items, selected) {
                            Ok(()) => {
                                let count = items.len();
                                let text = if matches!(choice, Edit::Clear) {
                                    format!("Removed tags from {count} selected.")
                                } else {
                                    format!("Applied #{} to {count} selected.", tag.key())
                                };
                                self.status = Some((text, false));
                                return true;
                            }
                            Err(message) => *error = Some(message),
                        }
                    }
                }
                Panel::Filter => {
                    if let Some(query) = self.tag_filters(ui) {
                        self.filter_by(query);
                        return true;
                    }
                    return super::answers::close(ui);
                }
            }
            false
        });
        if response.inner || response.should_close() {
            ctx.request_repaint();
        } else {
            self.commands.panel = Some(panel);
        }
    }

    fn tag_filters(&self, ui: &mut Ui) -> Option<String> {
        title(ui, "Filter this folder by tag");
        let mut labels = BTreeMap::new();
        if let Some(listing) = &self.tab().listing {
            for row in &listing.rows {
                if let Some(tag) = self.commands.tags.get(&row.entry.path) {
                    let (_, count) = labels.entry(tag.key()).or_insert((tag, 0usize));
                    *count += 1;
                }
            }
        }
        let mut query = None;
        if labels.is_empty() {
            ui.label("Select an item and press Ctrl+Shift+T to add a tag.");
        } else {
            egui::ScrollArea::vertical()
                .max_height(225.0)
                .show(ui, |ui| {
                    for (key, (tag, count)) in labels {
                        ui.horizontal(|ui| {
                            dot(ui, tag.hue);
                            let button = egui::Button::new(&tag.label)
                                .shortcut_text(format!("#{key}    {count}"))
                                .truncate();
                            if ui.add_sized([ui.available_width(), 28.0], button).clicked() {
                                query = Some(format!("#{key}"));
                            }
                        });
                    }
                });
            if ui.button("Show all tagged items").clicked() {
                query = Some("#".into());
            }
        }
        if !self.tab().filter.is_empty() && ui.button("Clear filter").clicked() {
            query = Some(String::new());
        }
        query
    }
}

fn title(ui: &mut Ui, title: &str) {
    ui.label(fonts::heading(ui.ctx(), title).size(18.0));
    ui.add_space(6.0);
}

#[derive(Clone, Copy)]
enum Edit {
    Apply,
    Clear,
    Cancel,
}

fn dot(ui: &mut Ui, hue: Hue) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(14.0, 18.0), egui::Sense::hover());
    ui.painter().circle_filled(rect.center(), 5.0, hue.color());
}

fn tag_editor(
    ui: &mut Ui,
    tags: &Tags,
    items: &[PathBuf],
    tag: &mut Tag,
    focus: bool,
    error: Option<&str>,
) -> Option<Edit> {
    let name = match items {
        [one] => one
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
        many => format!("{} selected items", many.len()),
    };
    title(ui, "Tag selection");
    ui.add(egui::Label::new(name).truncate());
    let mut result = None;
    let field = ui.add_sized(
        [ui.available_width(), wiz_ui::CONTROL_HEIGHT],
        wiz_ui::text_edit(ui, &mut tag.label)
            .char_limit(32)
            .hint_text("Label, e.g. Needs review"),
    );
    if focus {
        field.request_focus();
    }
    ui.horizontal_wrapped(|ui| {
        for hue in Hue::ALL {
            ui.horizontal(|ui| {
                dot(ui, hue);
                if ui.selectable_label(tag.hue == hue, hue.name()).clicked() {
                    tag.hue = hue;
                }
            });
        }
    });
    let choices = tags.choices();
    if !choices.is_empty() {
        ui.add_space(5.0);
        ui.weak("Reuse a tag");
        egui::ScrollArea::vertical()
            .max_height(86.0)
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    for choice in choices {
                        if ui
                            .button(egui::RichText::new(&choice.label).color(choice.hue.color()))
                            .clicked()
                        {
                            *tag = choice.clone();
                        }
                    }
                });
            });
    }
    ui.add_space(6.0);
    let muted = wiz_ui::palette(ui.ctx()).muted;
    if let Some(message) = error {
        ui.colored_label(wiz_ui::palette(ui.ctx()).danger, message);
    } else if tag.valid() {
        ui.colored_label(muted, format!("Filter this folder with #{}", tag.key()));
    } else {
        ui.colored_label(
            muted,
            "Use letters, numbers, spaces, underscores or hyphens.",
        );
    }
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        if items.iter().any(|item| tags.get(item).is_some())
            && ui.add(Button::quiet(Icon::Close, "Remove tag")).clicked()
        {
            result = Some(Edit::Clear);
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .add_enabled(tag.valid(), Button::primary(Icon::Check, "Apply tag"))
                .clicked()
                || tag.valid()
                    && field.lost_focus()
                    && ui.input(|i| i.key_pressed(egui::Key::Enter))
            {
                result = Some(Edit::Apply);
            }
            if ui.button("Cancel").clicked() {
                result = Some(Edit::Cancel);
            }
        });
    });
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn palette_runs_a_filtered_command_and_hands_off_to_the_tag_chooser() {
        let ctx = Context::default();
        crate::configure_ui(&ctx, true);
        let mut browser = Browser::new(std::env::temp_dir(), 0, &ctx, true).unwrap();
        let press = |key| egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        let draw = |browser: &mut Browser, events| {
            let input = egui::RawInput {
                events,
                ..Default::default()
            };
            let _ = ctx.run_ui(input, |ui| browser.commands_ui(ui.ctx()));
        };
        let grid = browser.views.grid();
        browser.command_palette();
        draw(&mut browser, vec![]);
        draw(&mut browser, vec![egui::Event::Text("thumbnail".into())]);
        draw(&mut browser, vec![press(egui::Key::Enter)]);
        assert_eq!(browser.views.grid(), !grid);
        assert!(!browser.commands.open());
        browser.command_palette();
        draw(&mut browser, vec![]);
        draw(&mut browser, vec![egui::Event::Text("filter tag".into())]);
        draw(&mut browser, vec![press(egui::Key::Enter)]);
        assert!(matches!(browser.commands.panel, Some(Panel::Filter)));
    }

    #[test]
    fn tag_filter_respects_filename_and_literal_hash() {
        assert!(matches_filter(
            "photo.jpg",
            Some("in-review"),
            "#in-review photo"
        ));
        assert!(!matches_filter("photo.jpg", Some("in-review"), "#in"));
        assert!(!matches_filter("photo.jpg", None, "#"));
        assert!(matches_filter("photo.jpg", Some("done"), "#"));
        assert!(matches_filter("#123.txt", None, "##123"));
        assert!(matches_filter("holiday.jpg", Some("done"), "holiday"));
    }
}

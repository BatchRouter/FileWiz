//! What the window for other apps draws below and above the list.
use eframe::egui::{self, ComboBox, Key, Ui};
use wiz_ui::{Button, Icon, Product, fonts};

use super::{Action, Browser, NAME_ID, answers};
use crate::choose::{Mode, clean, label};

impl Browser {
    pub(super) fn choose_actions(&mut self, ui: &mut Ui) {
        let available = self.available();
        ui.horizontal(|ui| {
            let button = Button::quiet(Icon::Folder, "New folder");
            if ui
                .add_enabled(available, button)
                .on_hover_text("Ctrl+Shift+N")
                .clicked()
            {
                self.action(Action::NewFolder);
            }
            self.view_menu(ui, true);
        });
    }

    pub(super) fn choose_row(&mut self, ui: &mut Ui) {
        let selected = !self.tab().selection.is_empty();
        let colors = wiz_ui::theme::current(Product::FileWiz);
        let Some(choose) = &mut self.choosing else {
            return;
        };
        let (mut yes, mut no) = (false, false);
        let mode = choose.request.mode;
        if mode == Mode::Save {
            ui.horizontal(|ui| {
                ui.label("Name");
                let id = egui::Id::new(NAME_ID);
                let field = ui.add(
                    wiz_ui::text_edit(ui, &mut choose.name)
                        .id(id)
                        .desired_width(ui.available_width()),
                );
                if std::mem::take(&mut choose.focus_name) {
                    field.request_focus();
                    // The name without its ending is typed over.
                    let stem = choose.name.rfind('.').filter(|&at| at > 0);
                    let stem = &choose.name[..stem.unwrap_or(choose.name.len())];
                    let mut state = egui::TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
                    let range = egui::text::CCursorRange::two(
                        egui::text::CCursor::new(0),
                        egui::text::CCursor::new(stem.chars().count()),
                    );
                    state.cursor.set_char_range(Some(range));
                    state.store(ui.ctx(), id);
                }
                if field.changed() {
                    choose.message = None;
                }
                yes |= field.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter));
            });
        } else if mode == Mode::SaveInto {
            let count = choose.request.files.len();
            ui.label(match count {
                1 => "1 file is saved into the chosen folder.".to_owned(),
                count => format!("{count} files are saved into the chosen folder."),
            });
        }
        if !choose.request.choices.is_empty() {
            ui.horizontal_wrapped(|ui| {
                let choices = choose.request.choices.iter().zip(&mut choose.values);
                for (at, (choice, value)) in choices.enumerate() {
                    if choice.options.is_empty() {
                        let mut on = value == "true";
                        if ui.checkbox(&mut on, label(&choice.label)).changed() {
                            *value = on.to_string();
                        }
                        continue;
                    }
                    ui.label(label(&choice.label));
                    let shown = choice.options.iter().find(|(id, _)| id == value);
                    ComboBox::from_id_salt(("filewiz-choice", at))
                        .selected_text(shown.map_or_else(String::new, |(_, name)| label(name)))
                        .show_ui(ui, |ui| {
                            for (id, name) in &choice.options {
                                ui.selectable_value(value, id.clone(), label(name));
                            }
                        });
                }
            });
        }
        if let Some(text) = choose.message.or_else(|| choose.refused()) {
            ui.label(egui::RichText::new(text).color(colors.danger));
        }
        let ready = !choose.busy()
            && choose.refused().is_none()
            && match mode {
                Mode::Open => choose.request.folder || selected,
                Mode::Save => !choose.name.is_empty(),
                Mode::SaveInto => true,
            };
        let mut kind = choose.kind;
        ui.horizontal(|ui| {
            let filters = &choose.request.filters;
            if !filters.is_empty() && !choose.request.folder {
                let name = |at: usize| clean(&filters[at].name, 60);
                ComboBox::from_id_salt("filewiz-kinds")
                    .width(220.0)
                    .truncate()
                    .selected_text(name(kind.min(filters.len() - 1)))
                    .show_ui(ui, |ui| {
                        for at in 0..filters.len() {
                            ui.selectable_value(&mut kind, at, name(at));
                        }
                    });
            }
            let (cancel, accept) = answers::answers(ui, &choose.accept, ready);
            no |= cancel;
            yes |= accept;
        });
        if kind != choose.kind {
            choose.kind = kind;
            let tab = self.tab_mut();
            tab.clear_selection();
            tab.listing = None;
            tab.refresh();
        }
        if no {
            self.cancel();
        } else if yes && ready {
            self.confirm();
        }
    }

    pub(super) fn show_replace_question(&mut self, ctx: &egui::Context) {
        let question = self.choosing.as_ref().and_then(|c| c.question.as_ref());
        let Some(text) = question.map(|(text, _)| text.clone()) else {
            return;
        };
        let mut answer = None;
        let response = egui::Modal::new(egui::Id::new("filewiz-replace")).show(ctx, |ui| {
            ui.set_width(374.0);
            ui.label(fonts::heading(ui.ctx(), "Replace").size(19.0));
            ui.add_space(9.0);
            ui.label(text);
            ui.label("What is in it now is lost.");
            let (no, yes) = answers::answers(ui, "Replace", true);
            if no || yes {
                answer = Some(yes);
            }
        });
        if response.should_close() {
            answer = answer.or(Some(false));
        }
        if let Some(yes) = answer {
            self.replace(yes);
        }
    }
}

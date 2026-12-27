//! What the window for other apps draws below and above the list.
use eframe::egui::{self, Key, Ui};
use wiz_ui::{Button, Dialog, Dropdown, Icon, Product};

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
                    let name = label(&choice.label);
                    ui.label(&name);
                    let names: Vec<_> = (choice.options.iter())
                        .map(|(id, name)| (id.clone(), label(name)))
                        .collect();
                    let options: Vec<_> = (names.iter())
                        .map(|(id, name)| (id.clone(), name.as_str()))
                        .collect();
                    ui.push_id(at, |ui| wiz_ui::dropdown(ui, &name, value, &options));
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
                let names: Vec<_> = (filters.iter())
                    .map(|filter| clean(&filter.name, 60))
                    .collect();
                let options: Vec<_> = (names.iter().map(String::as_str)).enumerate().collect();
                kind = kind.min(filters.len() - 1);
                ui.add(Dropdown::new("Kind of file", &mut kind, &options).width(220.0));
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
        let text = format!("{text}\nWhat is in it now is lost.");
        let answer = Dialog::new("Replace", &text)
            .yes("Replace")
            .width(374.0)
            .danger()
            .show(ctx);
        if let Some(yes) = answer {
            self.replace(yes);
        }
    }
}

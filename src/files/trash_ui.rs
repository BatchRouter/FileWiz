//! The Trash in the window: its buttons and the question before something is
//! deleted for good.
use std::path::PathBuf;

use eframe::egui::{Context, Ui};
use wiz_ui::{Button, Dialog, icons::Icon};

use super::Browser;
use super::model::Request;
use crate::file_ops::trash::Job;

/// What is about to be deleted for good.
pub(super) struct Forever {
    paths: Vec<PathBuf>,
    empty: bool,
}

/// The title, the sentence and the answer that does it.
fn question(count: usize, empty: bool) -> (&'static str, String, &'static str) {
    let items = if count == 1 { "item" } else { "items" };
    let text = format!("{count} {items} will be deleted forever. This cannot be undone.");
    if empty {
        ("Empty the trash?", text, "Empty the trash")
    } else {
        ("Delete forever?", text, "Delete forever")
    }
}

impl Browser {
    fn selected_paths(&self) -> Vec<PathBuf> {
        let tab = self.tab();
        let Some(listing) = &tab.listing else {
            return Vec::new();
        };
        listing
            .rows
            .iter()
            .map(|row| &row.entry.path)
            .filter(|path| tab.selection.contains(*path))
            .cloned()
            .collect()
    }

    fn trash_job(&mut self, job: Job) {
        if !self.operating {
            if let Job::Delete(paths) = &job {
                self.touched.clone_from(paths);
            }
            self.send(Request::Trash(job));
        }
    }

    pub(super) fn put_back(&mut self) {
        let paths = self.selected_paths();
        if self.available() && !paths.is_empty() {
            self.trash_job(Job::PutBack(paths));
        }
    }

    pub(super) fn ask_forever(&mut self) {
        let paths = self.selected_paths();
        if self.available() && !paths.is_empty() {
            self.forever = Some(Forever {
                paths,
                empty: false,
            });
        }
    }

    fn ask_empty(&mut self) {
        let Some(listing) = &self.tab().listing else {
            return;
        };
        let paths: Vec<_> = listing
            .rows
            .iter()
            .map(|row| row.entry.path.clone())
            .collect();
        if self.available() && !paths.is_empty() {
            self.forever = Some(Forever { paths, empty: true });
        }
    }

    pub(super) fn trash_bar(&mut self, ui: &mut Ui) {
        let some = self.available() && !self.tab().selection.is_empty();
        let any = self.available()
            && self
                .tab()
                .listing
                .as_ref()
                .is_some_and(|listing| !listing.rows.is_empty());
        ui.horizontal(|ui| {
            let back = Button::primary(Icon::Recovery, "Put back");
            if ui.add_enabled(some, back).clicked() {
                self.put_back();
            }
            let delete = Button::quiet(Icon::Close, "Delete forever");
            if ui
                .add_enabled(some, delete)
                .on_hover_text("Delete forever (Delete)")
                .clicked()
            {
                self.ask_forever();
            }
            let empty = Button::quiet(Icon::Trash, "Empty the trash");
            if ui.add_enabled(any, empty).clicked() {
                self.ask_empty();
            }
            ui.with_layout(
                eframe::egui::Layout::right_to_left(eframe::egui::Align::Center),
                |ui| self.view_menu(ui, true),
            );
        });
    }

    pub(super) fn show_trash_question(&mut self, ctx: &Context) {
        let Some(asked) = &self.forever else { return };
        let (title, text, yes) = question(asked.paths.len(), asked.empty);
        match Dialog::new(title, &text)
            .yes(yes)
            .no("Cancel")
            .danger()
            .show(ctx)
        {
            Some(true) => {
                if let Some(asked) = self.forever.take() {
                    self.trash_job(Job::Delete(asked.paths));
                }
            }
            Some(false) => self.forever = None,
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_question_says_how_many_and_that_it_is_for_good() {
        let (title, text, yes) = question(1, false);
        assert_eq!((title, yes), ("Delete forever?", "Delete forever"));
        assert_eq!(
            text,
            "1 item will be deleted forever. This cannot be undone."
        );
        let (title, text, _) = question(12, true);
        assert_eq!(title, "Empty the trash?");
        assert!(text.starts_with("12 items "));
    }
}

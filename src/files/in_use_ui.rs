//! "Used by" in the window: the programs that have an item open, and the
//! question before one is asked to close.
use std::path::PathBuf;

use eframe::egui::{self, Context};
use wiz_ui::{Dialog, fonts};

use super::Browser;
use super::model::Request;
use crate::file_ops::Operation;
use crate::in_use::{Holder, Users, is_busy};

#[derive(Default)]
pub(super) struct UsedBy {
    /// The item that was asked about, and what was found.
    shown: Option<(String, Users)>,
    asking: Option<Holder>,
}

impl UsedBy {
    pub fn dialog_open(&self) -> bool {
        self.shown.is_some() || self.asking.is_some()
    }
}

/// How the items are called in one sentence.
fn called(items: &[PathBuf]) -> String {
    match items {
        [one] => one
            .file_name()
            .unwrap_or(one.as_os_str())
            .to_string_lossy()
            .into_owned(),
        _ => format!("{} items", items.len()),
    }
}

impl Browser {
    /// Remembers what an operation is about, in case the system refuses it.
    pub(super) fn touch(&mut self, operation: &Operation) {
        self.touched = match operation {
            Operation::Rename { path, .. } => vec![path.clone()],
            Operation::Recycle { paths } | Operation::Transfer { paths, .. } => paths.clone(),
            Operation::Clipboard { paths, cut } => {
                self.cut = if *cut { paths.clone() } else { Vec::new() };
                Vec::new()
            }
            Operation::Paste { .. } => self.cut.clone(),
            _ => Vec::new(),
        };
    }

    pub(super) fn look_if_busy(&mut self, error: &str) {
        if is_busy(error) && !self.touched.is_empty() {
            let items = std::mem::take(&mut self.touched);
            self.used_by(items);
        }
    }

    pub(super) fn used_by(&mut self, items: Vec<PathBuf>) {
        let _ = self.requests.send(Request::InUse(items));
    }

    pub(super) fn show_users(&mut self, items: &[PathBuf], users: Users) {
        self.used_by.shown = Some((called(items), users));
    }

    pub(super) fn show_used_by(&mut self, ctx: &Context) {
        if let Some(holder) = &self.used_by.asking {
            let title = format!("Ask “{}” to close?", holder.name);
            let answer = Dialog::new(&title, "Unsaved work in it may be lost.")
                .yes("Ask it to close")
                .no("Cancel")
                .danger()
                .show(ctx);
            if let Some(yes) = answer {
                let holder = self.used_by.asking.take();
                if let Some(holder) = holder.filter(|_| yes) {
                    let _ = self.requests.send(Request::AskClose(holder));
                    self.used_by.shown = None;
                }
            }
            return;
        }
        let Some((item, users)) = &self.used_by.shown else {
            return;
        };
        let (mut close, mut asked) = (false, None);
        let response = egui::Modal::new(egui::Id::new("filewiz-used-by")).show(ctx, |ui| {
            ui.set_width(420.0);
            ui.label(fonts::heading(ui.ctx(), "Used by").size(19.0));
            ui.add_space(9.0);
            ui.label(users.summary(item));
            ui.add_space(6.0);
            egui::ScrollArea::vertical()
                .max_height(260.0)
                .show(ui, |ui| {
                    for holder in &users.holders {
                        ui.horizontal(|ui| {
                            ui.label(fonts::weight(ui.ctx(), &holder.name, fonts::LABEL));
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if holder.closable && ui.button("Ask it to close").clicked() {
                                        asked = Some(holder.clone());
                                    }
                                },
                            );
                        });
                    }
                });
            ui.add_space(13.0);
            close = ui.button("Close").clicked();
        });
        if asked.is_some() {
            self.used_by.asking = asked;
        } else if close || response.should_close() {
            self.used_by.shown = None;
        }
    }
}

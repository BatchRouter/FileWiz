//! The dialogs for archives: the password, where to extract to and how far a
//! job is.
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use eframe::egui::{self, Align2, Context, Key, Response, Ui, vec2};
use wiz_ui::{
    Button, fonts,
    icons::Icon,
    motion,
    transfer::{Amount, State as Running, Transfer},
};

use super::Browser;
use super::archive_ui::{Job, file_name, typed};
use super::model::byte_size;
use crate::archive::jobs;

/// A dialog that opens by itself is only measured in its first frame, which
/// forgets a request for the keyboard. So it is asked for until something has it.
fn keep_focus(ui: &Ui, field: &Response) {
    if !field.lost_focus() && ui.memory(|memory| memory.focused().is_none()) {
        field.request_focus();
        ui.ctx().request_repaint();
    }
}

/// What is done before this has passed needs no card.
const PATIENCE: Duration = Duration::from_millis(400);

impl Browser {
    pub(super) fn show_archive_dialogs(&mut self, ctx: &Context) {
        self.show_card(ctx);
        self.show_unlock(ctx);
        self.show_extract_to(ctx);
    }

    fn show_unlock(&mut self, ctx: &Context) {
        let Some(mut unlock) = self.archives.unlock.take() else {
            return;
        };
        let (mut submit, mut cancel) = (false, false);
        let response = egui::Modal::new(egui::Id::new("filewiz-password")).show(ctx, |ui| {
            ui.set_width(374.0);
            ui.label(fonts::heading(ui.ctx(), "Password").size(19.0));
            ui.add_space(9.0);
            let name = file_name(&unlock.archive);
            ui.label(format!("“{name}” is locked with a password."));
            if unlock.wrong {
                let danger = wiz_ui::palette(ui.ctx()).danger;
                ui.colored_label(danger, "That password did not work.");
            }
            let field = ui.add(
                wiz_ui::text_edit(ui, &mut unlock.password)
                    .password(true)
                    .hint_text("Password")
                    .desired_width(350.0),
            );
            keep_focus(ui, &field);
            let ready = !unlock.password.is_empty();
            submit = ready && field.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter));
            ui.add_space(13.0);
            ui.horizontal(|ui| {
                cancel = ui.button("Cancel").clicked();
                submit |= ui.add_enabled(ready, egui::Button::new("Unlock")).clicked();
            });
        });
        if cancel || response.should_close() {
            return;
        }
        if !submit {
            self.archives.unlock = Some(unlock);
            return;
        }
        jobs::unlock(&unlock.archive, unlock.password);
        match unlock.then {
            Some(mut job) => {
                if let Job::Extract { work, .. } = &mut job {
                    *work = Arc::default();
                }
                self.start(job);
            }
            None => self.tab_mut().refresh(),
        }
    }

    fn show_extract_to(&mut self, ctx: &Context) {
        let Some(mut asked) = self.archives.to.take() else {
            return;
        };
        let (mut submit, mut cancel) = (false, false);
        let response = egui::Modal::new(egui::Id::new("filewiz-extract-to")).show(ctx, |ui| {
            ui.set_width(460.0);
            ui.label(fonts::heading(ui.ctx(), "Extract to").size(19.0));
            ui.add_space(9.0);
            let field = ui.add(
                wiz_ui::text_edit(ui, &mut asked.folder)
                    .hint_text("Folder path")
                    .desired_width(440.0),
            );
            keep_focus(ui, &field);
            let ready = typed(&asked.folder).is_some();
            submit = ready && field.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter));
            ui.add_space(13.0);
            ui.horizontal(|ui| {
                cancel = ui.button("Cancel").clicked();
                submit |= ui
                    .add_enabled(ready, egui::Button::new("Extract"))
                    .clicked();
            });
        });
        if cancel || response.should_close() {
            return;
        }
        match typed(&asked.folder).filter(|_| submit) {
            Some(folder) => {
                let mut job = asked.job;
                if let Job::Extract { into, .. } = &mut job {
                    *into = jobs::Into::Folder(folder);
                }
                self.start(job);
            }
            None => self.archives.to = Some(asked),
        }
    }

    /// How far a job is, in the corner, with a button that stops it.
    fn show_card(&mut self, ctx: &Context) {
        let Some(card) = &mut self.archives.card else {
            return;
        };
        ctx.request_repaint_after(Duration::from_millis(100));
        let time = card.begun.elapsed();
        if time < PATIENCE {
            return;
        }
        let done = card.work.done.load(Ordering::Relaxed);
        let total = card.work.total.load(Ordering::Relaxed);
        let stopping = card.work.stop.load(Ordering::Relaxed);
        let amount = Amount {
            files: (0, 0),
            bytes: (done.min(total), total),
        };
        card.speed.record(time.as_secs_f64(), amount, false);
        let colors = wiz_ui::palette(ctx);
        let frame = egui::Frame::new()
            .fill(colors.panel)
            .stroke(egui::Stroke::new(1.0_f32, colors.line))
            .corner_radius(10)
            .inner_margin(16);
        let width = (ctx.content_rect().width() - 64.0).min(420.0);
        let mut stop = false;
        egui::Area::new("filewiz-archive-job".into())
            .anchor(Align2::RIGHT_BOTTOM, vec2(-16.0, -44.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                frame.show(ui, |ui| {
                    ui.set_width(width);
                    if total > 0 {
                        let transfer = Transfer {
                            title: &card.title,
                            places: &card.places,
                            current: "",
                            amount,
                            speed: &card.speed,
                            state: if stopping {
                                Running::Stopping
                            } else {
                                Running::Running
                            },
                            can_pause: false,
                        };
                        stop = transfer.show(ui, &mut card.details).is_some();
                        return;
                    }
                    ui.label(fonts::weight(ui.ctx(), &card.title, 600.0).size(15.0));
                    ui.label(egui::RichText::new(&card.places).color(colors.muted));
                    ui.horizontal(|ui| {
                        if motion::on(ui.ctx()) {
                            ui.add(egui::Spinner::new().size(14.0));
                        }
                        ui.label(if stopping {
                            "Stopping".to_owned()
                        } else {
                            format!("{} written", byte_size(done))
                        });
                        let button = Button::quiet(Icon::Stop, "Stop");
                        stop = ui.add_enabled(!stopping, button).clicked();
                    });
                });
            });
        if stop {
            card.work.stop.store(true, Ordering::Relaxed);
        }
    }
}

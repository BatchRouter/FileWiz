//! The dialogs for archives: the password, where to extract to and how far a
//! job is.
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use eframe::egui::{self, Align2, Context, vec2};
use wiz_ui::{
    Button, Dialog, fonts,
    icons::Icon,
    motion,
    transfer::{Amount, State as Running, Transfer},
};

use super::Browser;
use super::archive_ui::{Job, file_name, typed};
use crate::archive::jobs;
use wiz_base::size::size;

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
        let name = file_name(&unlock.archive);
        let text = format!("“{name}” is locked with a password.");
        let answer = Dialog::new("Password", &text)
            .yes("Unlock")
            .width(374.0)
            .ready(!unlock.password.is_empty())
            .error(unlock.wrong.then_some("That password did not work."))
            .show_with(ctx, |ui| {
                ui.add(
                    wiz_ui::text_edit(ui, &mut unlock.password)
                        .password(true)
                        .hint_text("Password")
                        .desired_width(f32::INFINITY),
                );
            });
        if answer == Some(false) {
            return;
        }
        // The field can have changed in the frame of the answer.
        if answer.is_none() || unlock.password.is_empty() {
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
        let ready = typed(&asked.folder).is_some();
        let answer = Dialog::new("Extract to", "")
            .yes("Extract")
            .width(460.0)
            .ready(ready)
            .show_with(ctx, |ui| {
                ui.add(
                    wiz_ui::text_edit(ui, &mut asked.folder)
                        .hint_text("Folder path")
                        .desired_width(f32::INFINITY),
                );
            });
        if answer == Some(false) {
            return;
        }
        match typed(&asked.folder).filter(|_| answer == Some(true)) {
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
                            format!("{} written", size(done))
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
